//! `POST /api/upload`: one character login's achievement messages, sent by a paired app.
//!
//! The server decodes the raw messages itself (the app's own reading is only for display), then:
//! - nothing changed since the roster's head: counted in `roster_seen`, nothing else stored;
//! - the login is older than the head's (a late upload): counted, not diffed;
//! - something changed: a new diff, its ops and the current-state tables, in one transaction;
//! - nothing decodable: the raw bytes are kept until a fixed decoder can read them.
//!
//! Raw bytes of stored uploads go to `<data>/raw/<roster>/<upload>.bin.gz`: kept 14 days (the
//! newest per roster longer), or with no limit while they don't decode.

use std::collections::BTreeMap;
use std::io::Write;

use axum::extract::{FromRequestParts, State};
use axum::http::request::Parts;
use axum::http::{header, StatusCode};
use axum::Json;
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{Postgres, Transaction};

use arkward_core::datetime::GameDateTime;
use arkward_core::history::{apply, diff, Observed, Op, RosterState};
use arkward_core::session::{LoginCollector, LoginSnapshot};

use crate::util::{hash_token, ApiError, ApiResult, App};

/// Days a decoded upload's raw bytes are kept.
const RAW_DAYS: i32 = 14;
/// Most characters one roster can have, with room to spare (the game allows 24 slots).
const MAX_CHARACTERS: usize = 40;
/// Most messages one upload may carry (a login sends about 5).
const MAX_PAYLOADS: usize = 64;
/// Context messages kept per upload, and the largest one accepted.
const MAX_CONTEXT: usize = 8;
const MAX_CONTEXT_BYTES: usize = 64 * 1024;
/// Share of a roster's completed steps a login of that roster must still show. Steps never get
/// uncompleted, so a login missing more belongs to another roster of the same game account.
const KEEP_SHARE: f64 = 0.9;
/// A roster with fewer completed steps than this is only recognised by its characters' names:
/// a fresh roster's few steps would fit almost any login.
const SMALL_ROSTER: i64 = 20;
/// Version of the decoder that produced a diff, stored with it.
const DECODER_VERSION: &str = concat!("arkward-server ", env!("CARGO_PKG_VERSION"));

/// The paired device an upload comes from (`Authorization: Bearer ard_…`).
pub struct Device {
    pub id: i64,
    pub account_id: i64,
}

impl FromRequestParts<App> for Device {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self, Self::Rejection> {
        let unauthorized = ApiError(StatusCode::UNAUTHORIZED, "device not paired");
        let token = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .ok_or(unauthorized)?;
        let row: Option<(i64, i64)> = sqlx::query_as(
            "UPDATE device SET last_seen_at = now() WHERE token_hash = $1 RETURNING id, account_id",
        )
        .bind(hash_token(token))
        .fetch_optional(&app.db)
        .await?;
        let (id, account_id) =
            row.ok_or(ApiError(StatusCode::UNAUTHORIZED, "device not paired"))?;
        Ok(Device { id, account_id })
    }
}

#[derive(Deserialize)]
pub struct UploadBody {
    app_version: String,
    /// The game's client build, e.g. `20261216_353`, when the app could read it.
    build: Option<String>,
    /// When the login happened, by the app's clock (milliseconds since 1970).
    login_at_ms: i64,
    /// The roster's owner number as the app read it; must match what the server decodes.
    owner_key: String,
    character: Option<Character>,
    /// All characters of the roster, from the character-select screen; empty if not seen.
    #[serde(default)]
    characters: Vec<String>,
    /// The raw nineveh messages of the login, base64.
    payloads: Vec<String>,
    /// The messages the character and roster names came from (world entry, character list),
    /// base64. Only stored, to work out how the game identifies a roster's server.
    #[serde(default)]
    context: Vec<String>,
}

#[derive(Deserialize)]
struct Character {
    /// Not read from the game yet: empty until it is.
    #[serde(default)]
    region: String,
    name: String,
}

pub async fn upload(
    State(app): State<App>,
    device: Device,
    Json(body): Json<UploadBody>,
) -> ApiResult<Json<Value>> {
    let bad = |m| ApiError(StatusCode::UNPROCESSABLE_ENTITY, m);
    let owner: u64 = body
        .owner_key
        .parse()
        .map_err(|_| bad("owner_key is not a number"))?;
    if body.payloads.is_empty() || body.payloads.len() > MAX_PAYLOADS {
        return Err(bad("wrong number of payloads"));
    }
    let payloads: Vec<Vec<u8>> = body
        .payloads
        .iter()
        .map(|p| STANDARD.decode(p))
        .collect::<Result<_, _>>()
        .map_err(|_| bad("payload is not base64"))?;
    let snapshot = decode(&payloads);
    if let Some(s) = &snapshot {
        match s.owner {
            Some(o) if o != owner => return Err(bad("owner_key doesn't match the data")),
            _ => {}
        }
    }

    let context: Vec<Vec<u8>> = body
        .context
        .iter()
        .take(MAX_CONTEXT)
        .filter_map(|p| STANDARD.decode(p).ok())
        .filter(|p| p.len() <= MAX_CONTEXT_BYTES)
        .collect();

    let clean = |n: &str| -> String { n.trim().chars().take(32).collect() };
    let character = body.character.as_ref().map(|c| clean(&c.name));
    let listed: Vec<String> = body
        .characters
        .iter()
        .take(MAX_CHARACTERS)
        .map(|n| clean(n))
        .filter(|n| !n.is_empty())
        .collect();
    let mut tx = app.db.begin().await?;
    let roster = roster_for(
        &mut tx,
        owner,
        device.account_id,
        snapshot.as_ref(),
        character.as_deref().filter(|c| !c.is_empty()),
        &listed,
    )
    .await?;
    let mut names: Vec<(String, String)> = body
        .characters
        .iter()
        .take(MAX_CHARACTERS)
        .map(|n| (String::new(), clean(n)))
        .filter(|(_, n)| !n.is_empty())
        .collect();
    if let Some(c) = &body.character {
        let c = (c.region.trim().chars().take(16).collect(), clean(&c.name));
        if !c.1.is_empty() && !names.contains(&c) {
            names.push(c);
        }
    }
    // Lists only add characters: some lists the game sends hold only part of the roster, so a
    // name missing from one says nothing. The owner removes characters on the website.
    let known: Vec<String> =
        sqlx::query_scalar("SELECT DISTINCT name FROM roster_character WHERE roster_id = $1")
            .bind(roster.id)
            .fetch_all(&mut *tx)
            .await?;
    let mut added: Vec<&str> = Vec::new();
    for (_, n) in &names {
        if !known.contains(n) && !added.contains(&n.as_str()) {
            added.push(n);
        }
    }
    // The main: first of the longest character-select list seen (highest item level first).
    let list: Vec<&str> = body
        .characters
        .iter()
        .map(|n| n.trim())
        .filter(|n| !n.is_empty())
        .take(MAX_CHARACTERS)
        .collect();
    if let Some(first) = list.first() {
        sqlx::query(
            "UPDATE roster SET main_character = $2, list_len = $3
             WHERE id = $1 AND list_len <= $3 AND NOT main_locked",
        )
        .bind(roster.id)
        .bind(clean(first))
        .bind(list.len() as i16)
        .execute(&mut *tx)
        .await?;
    }
    let main: Option<String> =
        sqlx::query_scalar("SELECT main_character FROM roster WHERE id = $1")
            .bind(roster.id)
            .fetch_one(&mut *tx)
            .await?;
    // What the app shows the player about this upload.
    let info = json!({
        "id": roster.id,
        "created": roster.created,
        "main": main.as_deref().or(names.first().map(|(_, n)| n.as_str())),
        "added": added,
    });
    let reply = |mut v: Value| {
        v["roster"] = info.clone();
        Json(v)
    };
    for (region, name) in &names {
        sqlx::query(
            "INSERT INTO roster_character (roster_id, region, name) VALUES ($1, $2, $3)
             ON CONFLICT (roster_id, region, name) DO UPDATE SET last_seen_at = now()",
        )
        .bind(roster.id)
        .bind(region)
        .bind(name)
        .execute(&mut *tx)
        .await?;
    }

    let login_at = body.login_at_ms as f64 / 1000.0;
    let content_hash = content_hash(&payloads);
    let meta = Meta {
        data_dir: &app.cfg.data_dir,
        context: &context,
        device_id: device.id,
        login_at,
        build: body.build.as_deref(),
        app_version: &body.app_version,
        content_hash: &content_hash,
    };

    let Some(snapshot) = snapshot else {
        let upload_id = insert_upload(&mut tx, roster.id, &meta, "undecodable", None).await?;
        store_raw(&app, &mut tx, roster.id, upload_id, &payloads, None).await?;
        tx.commit().await?;
        tracing::warn!(roster = roster.id, "upload could not be decoded; raw kept");
        return Ok(reply(json!({ "outcome": "undecodable" })));
    };

    let state = load_state(&mut tx, roster.id).await?;
    if let Some(head) = &roster.head_hash {
        if state.hash().as_slice() != head.as_slice() {
            tracing::error!(
                roster = roster.id,
                "current state doesn't match the head hash"
            );
            return Err(ApiError(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal error",
            ));
        }
    }

    let observed = Observed::from_snapshot(&snapshot);
    let ops = diff(&state, &observed);
    if ops.is_empty() {
        seen(&mut tx, roster.id, login_at).await?;
        tx.commit().await?;
        return Ok(reply(json!({ "outcome": "unchanged" })));
    }
    if is_late(&mut tx, &roster, login_at).await? {
        let upload_id = insert_upload(&mut tx, roster.id, &meta, "late", None).await?;
        store_raw(
            &app,
            &mut tx,
            roster.id,
            upload_id,
            &payloads,
            Some(RAW_DAYS),
        )
        .await?;
        seen(&mut tx, roster.id, login_at).await?;
        tx.commit().await?;
        return Ok(reply(json!({ "outcome": "late" })));
    }

    let mut next = state.clone();
    apply(&mut next, &ops).map_err(|e| {
        tracing::error!(
            roster = roster.id,
            "diff doesn't apply to its own base: {e}"
        );
        ApiError(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
    })?;
    let seq = roster.head_seq.map_or(0, |s| s + 1);
    let upload_id = insert_upload(&mut tx, roster.id, &meta, "new_diff", Some(seq)).await?;
    write_diff(&mut tx, roster.id, seq, upload_id, &state, &next, &ops).await?;
    write_current_state(&mut tx, roster.id, seq, &ops).await?;
    sqlx::query("UPDATE roster SET head_seq = $2, head_hash = $3 WHERE id = $1")
        .bind(roster.id)
        .bind(seq)
        .bind(next.hash().to_vec())
        .execute(&mut *tx)
        .await?;
    seen(&mut tx, roster.id, login_at).await?;
    store_raw(
        &app,
        &mut tx,
        roster.id,
        upload_id,
        &payloads,
        Some(RAW_DAYS),
    )
    .await?;
    tx.commit().await?;
    tracing::info!(roster = roster.id, seq, ops = ops.len(), "new diff");
    Ok(reply(
        json!({ "outcome": "new_diff", "seq": seq, "ops": ops.len() }),
    ))
}

/// Runs the payloads through the same login collector the app uses.
fn decode(payloads: &[Vec<u8>]) -> Option<LoginSnapshot> {
    let mut c = LoginCollector::new();
    let mut last = None;
    for (i, p) in payloads.iter().enumerate() {
        if let Some(s) = c.push(i as u64, p) {
            last = Some(s);
        }
    }
    c.poll(u64::MAX).or(last)
}

fn content_hash(payloads: &[Vec<u8>]) -> Vec<u8> {
    let mut h = Sha256::new();
    for p in payloads {
        h.update((p.len() as u32).to_le_bytes());
        h.update(p);
    }
    h.finalize().to_vec()
}

struct Roster {
    id: i64,
    head_seq: Option<i32>,
    head_hash: Option<Vec<u8>>,
    /// Made by this upload: the app tells the player a new roster was registered.
    created: bool,
}

struct Meta<'a> {
    data_dir: &'a std::path::Path,
    context: &'a [Vec<u8>],
    device_id: i64,
    login_at: f64,
    build: Option<&'a str>,
    app_version: &'a str,
    content_hash: &'a [u8],
}

/// The roster this login belongs to, created on its first upload; locked for the rest of the
/// transaction, so two uploads of one roster never diff against the same head.
///
/// The owner number in the game's messages belongs to the game account, and an account has a
/// roster on every server it plays: one owner can have several rosters. Among them, a login goes
/// to the roster that has its character, else the one sharing names with its character list,
/// else the one whose completed steps it still shows (the biggest, if several do). A login that
/// fits none starts a new roster. A login whose character is on a roster but whose achievements
/// don't fit it is refused: storing it would wipe that roster.
async fn roster_for(
    tx: &mut Transaction<'_, Postgres>,
    owner: u64,
    account_id: i64,
    snapshot: Option<&LoginSnapshot>,
    character: Option<&str>,
    listed: &[String],
) -> ApiResult<Roster> {
    let owner_key = owner as i64;
    // One owner at a time, so two first uploads can't both create a roster.
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(owner_key)
        .execute(&mut **tx)
        .await?;
    let (ids, steps): (Vec<i32>, Vec<i16>) = snapshot
        .map(|s| {
            s.completed
                .iter()
                .map(|c| (c.achievement_id as i32, i16::from(c.step)))
                .unzip()
        })
        .unwrap_or_default();
    let listed: Vec<String> = listed.iter().map(|n| n.to_lowercase()).collect();
    let rows: Vec<Candidate> = sqlx::query_as(
        "SELECT r.id, r.account_id, r.head_seq, r.head_hash,
           EXISTS (SELECT 1 FROM roster_character c WHERE c.roster_id = r.id AND lower(c.name) = lower($2)),
           (SELECT count(DISTINCT lower(c.name)) FROM roster_character c
             WHERE c.roster_id = r.id AND lower(c.name) = ANY($3)),
           (SELECT count(*) FROM roster_step s WHERE s.roster_id = r.id),
           (SELECT count(*) FROM roster_step s
             JOIN unnest($4::integer[], $5::smallint[]) AS n(a, st) ON s.achievement_id = n.a AND s.step = n.st
             WHERE s.roster_id = r.id)
         FROM roster r WHERE r.owner_key = $1 ORDER BY r.id FOR UPDATE OF r",
    )
    .bind(owner_key)
    .bind(character)
    .bind(&listed)
    .bind(&ids)
    .bind(&steps)
    .fetch_all(&mut **tx)
    .await?;
    let decoded = snapshot.is_some();
    let picked = match pick(&rows, decoded) {
        Pick::Roster(i) => Some(&rows[i]),
        Pick::New => None,
        Pick::Mismatch(i) => {
            tracing::warn!(
                roster = rows[i].0,
                kept = rows[i].7,
                total = rows[i].6,
                "login's character is on this roster but its achievements aren't"
            );
            return Err(ApiError(
                StatusCode::UNPROCESSABLE_ENTITY,
                "this login's achievements don't match the roster its character is on",
            ));
        }
    };
    if let Some(r) = picked.or(rows.first()) {
        if r.1 != account_id {
            tracing::warn!(
                roster = r.0,
                account_id,
                "upload for a game account linked to another account"
            );
            return Err(ApiError(
                StatusCode::CONFLICT,
                "this roster is linked to another account",
            ));
        }
    }
    if let Some(r) = picked {
        return Ok(Roster {
            id: r.0,
            head_seq: r.2,
            head_hash: r.3.clone(),
            created: false,
        });
    }
    // A new roster needs the owner number confirmed by the data itself.
    if snapshot.and_then(|s| s.owner) != Some(owner) {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "a new roster's first upload must contain its progress message",
        ));
    }
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO roster (owner_key, account_id) VALUES ($1, $2) RETURNING id",
    )
    .bind(owner_key)
    .bind(account_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(Roster {
        id,
        head_seq: None,
        head_hash: None,
        created: true,
    })
}

/// id, account, head seq, head hash, has the character, names shared with the list, completed
/// steps, of them still in this login.
type Candidate = (i64, i64, Option<i32>, Option<Vec<u8>>, bool, i64, i64, i64);

#[derive(Debug, PartialEq)]
enum Pick {
    Roster(usize),
    New,
    Mismatch(usize),
}

/// Which of an owner's rosters a login belongs to (see [`roster_for`]). `decoded`: whether the
/// login's achievements are known; if not, they can't rule a roster out.
fn pick(rows: &[Candidate], decoded: bool) -> Pick {
    let fits = |r: &Candidate| {
        let (total, kept) = (r.6, r.7);
        !decoded || total < SMALL_ROSTER || kept as f64 >= KEEP_SHARE * total as f64
    };
    if let Some(i) = rows.iter().position(|r| r.4) {
        return if fits(&rows[i]) {
            Pick::Roster(i)
        } else {
            Pick::Mismatch(i)
        };
    }
    if let Some((i, _)) = rows
        .iter()
        .enumerate()
        .filter(|(_, r)| r.5 > 0 && fits(r))
        .max_by_key(|(_, r)| r.5)
    {
        return Pick::Roster(i);
    }
    if !decoded {
        // Nothing to compare: only a single roster is a safe guess.
        return if rows.len() == 1 {
            Pick::Roster(0)
        } else {
            Pick::New
        };
    }
    rows.iter()
        .enumerate()
        .filter(|(_, r)| r.6 >= SMALL_ROSTER && fits(r))
        .max_by_key(|(_, r)| r.6)
        .map_or(Pick::New, |(i, _)| Pick::Roster(i))
}

async fn insert_upload(
    tx: &mut Transaction<'_, Postgres>,
    roster_id: i64,
    m: &Meta<'_>,
    outcome: &str,
    seq: Option<i32>,
) -> ApiResult<i64> {
    let id = insert_upload_row(tx, roster_id, m, outcome, seq).await?;
    if !m.context.is_empty() {
        store_context(m.data_dir, tx, roster_id, id, m.context).await?;
    }
    Ok(id)
}

async fn insert_upload_row(
    tx: &mut Transaction<'_, Postgres>,
    roster_id: i64,
    m: &Meta<'_>,
    outcome: &str,
    seq: Option<i32>,
) -> ApiResult<i64> {
    Ok(sqlx::query_scalar(
        "INSERT INTO upload (roster_id, device_id, login_at, build, app_version, content_hash, outcome, diff_seq)
         VALUES ($1, $2, to_timestamp($3), $4, $5, $6, $7, $8) RETURNING id",
    )
    .bind(roster_id)
    .bind(m.device_id)
    .bind(m.login_at)
    .bind(m.build)
    .bind(m.app_version)
    .bind(m.content_hash)
    .bind(outcome)
    .bind(seq)
    .fetch_one(&mut **tx)
    .await?)
}

async fn seen(tx: &mut Transaction<'_, Postgres>, roster_id: i64, login_at: f64) -> ApiResult<()> {
    sqlx::query(
        "INSERT INTO roster_seen (roster_id, day, first_at, last_at, count)
         VALUES ($1, (to_timestamp($2) AT TIME ZONE 'UTC')::date, to_timestamp($2), to_timestamp($2), 1)
         ON CONFLICT (roster_id, day) DO UPDATE SET
           first_at = least(roster_seen.first_at, EXCLUDED.first_at),
           last_at = greatest(roster_seen.last_at, EXCLUDED.last_at),
           count = roster_seen.count + 1",
    )
    .bind(roster_id)
    .bind(login_at)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Whether this login happened before the login that produced the roster's head.
async fn is_late(
    tx: &mut Transaction<'_, Postgres>,
    roster: &Roster,
    login_at: f64,
) -> ApiResult<bool> {
    let Some(head) = roster.head_seq else {
        return Ok(false);
    };
    let late: Option<bool> = sqlx::query_scalar(
        "SELECT u.login_at > to_timestamp($3) FROM diff d JOIN upload u ON u.id = d.upload_id
         WHERE d.roster_id = $1 AND d.seq = $2",
    )
    .bind(roster.id)
    .bind(head)
    .bind(login_at)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(late.unwrap_or(false))
}

fn date_text(d: &GameDateTime) -> String {
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
        d.year, d.month, d.day, d.hour, d.minute, d.second, d.millisecond
    )
}

fn parse_date(s: &str) -> Option<GameDateTime> {
    // "YYYY-MM-DD HH:MM:SS.mmm", as `to_char` writes it.
    fn n<T: std::str::FromStr>(s: &str, r: std::ops::Range<usize>) -> Option<T> {
        s.get(r)?.parse().ok()
    }
    Some(GameDateTime {
        year: n(s, 0..4)?,
        month: n(s, 5..7)?,
        day: n(s, 8..10)?,
        hour: n(s, 11..13)?,
        minute: n(s, 14..16)?,
        second: n(s, 17..19)?,
        millisecond: n(s, 20..23)?,
    })
}

pub(crate) async fn load_state(
    tx: &mut Transaction<'_, Postgres>,
    roster_id: i64,
) -> ApiResult<RosterState> {
    let steps: Vec<(i32, i16, String)> = sqlx::query_as(
        "SELECT achievement_id, step, to_char(completed_at, 'YYYY-MM-DD HH24:MI:SS.MS')
         FROM roster_step WHERE roster_id = $1",
    )
    .bind(roster_id)
    .fetch_all(&mut **tx)
    .await?;
    let progress: Vec<(i32, i16, Vec<i64>)> = sqlx::query_as(
        r#"SELECT achievement_id, step, "values" FROM roster_progress WHERE roster_id = $1"#,
    )
    .bind(roster_id)
    .fetch_all(&mut **tx)
    .await?;
    let mut state = RosterState::default();
    for (a, s, at) in steps {
        let at = parse_date(&at).ok_or_else(|| {
            tracing::error!(roster_id, "unreadable stored date {at}");
            ApiError(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
        })?;
        state.steps.insert((a as u32, s as u8), at);
    }
    for (a, s, v) in progress {
        state.progress.insert(
            (a as u32, s as u8),
            v.into_iter().map(|x| x as u32).collect(),
        );
    }
    Ok(state)
}

/// Column arrays for `INSERT … SELECT FROM unnest(…)`: one entry per op.
#[derive(Default)]
struct OpColumns {
    kind: Vec<&'static str>,
    achievement: Vec<i32>,
    step: Vec<i16>,
    old: Vec<Option<String>>,
    new: Vec<Option<String>>,
    at: Vec<Option<String>>,
}

fn values_json(v: &[u32]) -> Option<String> {
    Some(serde_json::to_string(v).expect("numbers serialize"))
}

impl OpColumns {
    fn of(ops: &[Op]) -> Self {
        let mut c = OpColumns::default();
        for op in ops {
            let (kind, a, s, old, new, at) = match op {
                Op::StepCompleted {
                    achievement_id,
                    step,
                    at,
                } => (
                    "step_completed",
                    *achievement_id,
                    *step,
                    None,
                    None,
                    Some(date_text(at)),
                ),
                Op::StepGone {
                    achievement_id,
                    step,
                    at,
                } => (
                    "step_gone",
                    *achievement_id,
                    *step,
                    None,
                    None,
                    Some(date_text(at)),
                ),
                Op::ProgressAdded {
                    achievement_id,
                    step,
                    values,
                } => (
                    "progress_added",
                    *achievement_id,
                    *step,
                    None,
                    values_json(values),
                    None,
                ),
                Op::ProgressChanged {
                    achievement_id,
                    step,
                    old,
                    new,
                } => (
                    "progress_changed",
                    *achievement_id,
                    *step,
                    values_json(old),
                    values_json(new),
                    None,
                ),
                Op::ProgressGone {
                    achievement_id,
                    step,
                    old,
                } => (
                    "progress_gone",
                    *achievement_id,
                    *step,
                    values_json(old),
                    None,
                    None,
                ),
            };
            c.kind.push(kind);
            c.achievement.push(a as i32);
            c.step.push(i16::from(s));
            c.old.push(old);
            c.new.push(new);
            c.at.push(at);
        }
        c
    }
}

/// Turns a JSON array text column into a `bigint[]` (NULL stays NULL). Values are u32, so they
/// need more than a signed `integer`.
const INTS: &str = "CASE WHEN {} IS NULL THEN NULL ELSE ARRAY(SELECT jsonb_array_elements_text({}::jsonb)::bigint) END";

fn ints(col: &str) -> String {
    INTS.replace("{}", col)
}

pub(crate) async fn write_diff(
    tx: &mut Transaction<'_, Postgres>,
    roster_id: i64,
    seq: i32,
    upload_id: i64,
    base: &RosterState,
    result: &RosterState,
    ops: &[Op],
) -> ApiResult<()> {
    // Diff #0 holds the whole first upload: one compressed blob instead of thousands of rows.
    let base_ops = (seq == 0).then(|| {
        let json = serde_json::to_vec(ops).expect("ops serialize");
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(&json).expect("in-memory write");
        gz.finish().expect("in-memory write")
    });
    sqlx::query(
        "INSERT INTO diff (roster_id, seq, upload_id, base_hash, result_hash, decoder_version, base_ops)
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(roster_id)
    .bind(seq)
    .bind(upload_id)
    .bind(base.hash().to_vec())
    .bind(result.hash().to_vec())
    .bind(DECODER_VERSION)
    .bind(base_ops)
    .execute(&mut **tx)
    .await?;
    if seq == 0 {
        return Ok(());
    }
    let c = OpColumns::of(ops);
    let n: Vec<i32> = (0..ops.len() as i32).collect();
    sqlx::query(&format!(
        "INSERT INTO diff_op (roster_id, seq, n, kind, achievement_id, step, old_values, new_values, completed_at)
         SELECT $1, $2, n, kind, a, s, {}, {}, at::timestamp(3)
         FROM unnest($3::integer[], $4::text[], $5::integer[], $6::smallint[], $7::text[], $8::text[], $9::text[])
           AS t(n, kind, a, s, o, nw, at)",
        ints("o"),
        ints("nw")
    ))
    .bind(roster_id)
    .bind(seq)
    .bind(&n)
    .bind(&c.kind)
    .bind(&c.achievement)
    .bind(&c.step)
    .bind(&c.old)
    .bind(&c.new)
    .bind(&c.at)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Brings `roster_step` / `roster_progress` to the new head. Gone rows are deleted first, so a
/// re-dated step (gone, then completed) ends with its new date.
pub(crate) async fn write_current_state(
    tx: &mut Transaction<'_, Postgres>,
    roster_id: i64,
    seq: i32,
    ops: &[Op],
) -> ApiResult<()> {
    let mut gone_steps: (Vec<i32>, Vec<i16>) = Default::default();
    let mut new_steps: (Vec<i32>, Vec<i16>, Vec<String>) = Default::default();
    let mut gone_progress: (Vec<i32>, Vec<i16>) = Default::default();
    let mut set_progress: BTreeMap<(i32, i16), String> = BTreeMap::new();
    for op in ops {
        match op {
            Op::StepGone {
                achievement_id,
                step,
                ..
            } => {
                gone_steps.0.push(*achievement_id as i32);
                gone_steps.1.push(i16::from(*step));
            }
            Op::StepCompleted {
                achievement_id,
                step,
                at,
            } => {
                new_steps.0.push(*achievement_id as i32);
                new_steps.1.push(i16::from(*step));
                new_steps.2.push(date_text(at));
            }
            Op::ProgressGone {
                achievement_id,
                step,
                ..
            } => {
                gone_progress.0.push(*achievement_id as i32);
                gone_progress.1.push(i16::from(*step));
            }
            Op::ProgressAdded {
                achievement_id,
                step,
                values,
            }
            | Op::ProgressChanged {
                achievement_id,
                step,
                new: values,
                ..
            } => {
                set_progress.insert(
                    (*achievement_id as i32, i16::from(*step)),
                    values_json(values).expect("json"),
                );
            }
        }
    }
    sqlx::query(
        "DELETE FROM roster_step r USING unnest($2::integer[], $3::smallint[]) AS t(a, s)
         WHERE r.roster_id = $1 AND r.achievement_id = t.a AND r.step = t.s",
    )
    .bind(roster_id)
    .bind(&gone_steps.0)
    .bind(&gone_steps.1)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "INSERT INTO roster_step (roster_id, achievement_id, step, completed_at, since_seq)
         SELECT $1, a, s, at::timestamp(3), $5 FROM unnest($2::integer[], $3::smallint[], $4::text[]) AS t(a, s, at)",
    )
    .bind(roster_id)
    .bind(&new_steps.0)
    .bind(&new_steps.1)
    .bind(&new_steps.2)
    .bind(seq)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "DELETE FROM roster_progress r USING unnest($2::integer[], $3::smallint[]) AS t(a, s)
         WHERE r.roster_id = $1 AND r.achievement_id = t.a AND r.step = t.s",
    )
    .bind(roster_id)
    .bind(&gone_progress.0)
    .bind(&gone_progress.1)
    .execute(&mut **tx)
    .await?;
    let (a, s, v): (Vec<i32>, Vec<i16>, Vec<String>) = set_progress
        .into_iter()
        .map(|((a, s), v)| (a, s, v))
        .fold(Default::default(), |mut acc, (a, s, v)| {
            acc.0.push(a);
            acc.1.push(s);
            acc.2.push(v);
            acc
        });
    sqlx::query(&format!(
        r#"INSERT INTO roster_progress (roster_id, achievement_id, step, "values", since_seq)
           SELECT $1, a, s, {}, $5 FROM unnest($2::integer[], $3::smallint[], $4::text[]) AS t(a, s, v)
           ON CONFLICT (roster_id, achievement_id, step)
           DO UPDATE SET "values" = EXCLUDED."values", since_seq = EXCLUDED.since_seq"#,
        ints("v")
    ))
    .bind(roster_id)
    .bind(&a)
    .bind(&s)
    .bind(&v)
    .bind(seq)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Writes the raw payloads (length-prefixed, gzip) and records them. `keep_days: None` = keep
/// until decoded. Afterwards removes this roster's expired raw files, except its newest.
/// Keeps a login's context messages (see [`UploadBody::context`]) as
/// `raw/<roster>/<upload>.ctx.bin.gz`, in the same length-prefixed format as the raw upload.
async fn store_context(
    data_dir: &std::path::Path,
    tx: &mut Transaction<'_, Postgres>,
    roster_id: i64,
    upload_id: i64,
    payloads: &[Vec<u8>],
) -> ApiResult<()> {
    let rel = format!("raw/{roster_id}/{upload_id}.ctx.bin.gz");
    write_payloads(&data_dir.join(&rel), payloads)?;
    sqlx::query("INSERT INTO upload_context (upload_id, path) VALUES ($1, $2)")
        .bind(upload_id)
        .bind(&rel)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// Writes payloads gzipped, each prefixed with its `u32` length.
fn write_payloads(path: &std::path::Path, payloads: &[Vec<u8>]) -> ApiResult<()> {
    let io_err = |e: std::io::Error| {
        tracing::error!("raw file: {e}");
        ApiError(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
    };
    std::fs::create_dir_all(path.parent().expect("has a parent")).map_err(io_err)?;
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    for p in payloads {
        gz.write_all(&(p.len() as u32).to_le_bytes())
            .map_err(io_err)?;
        gz.write_all(p).map_err(io_err)?;
    }
    std::fs::write(path, gz.finish().map_err(io_err)?).map_err(io_err)
}

async fn store_raw(
    app: &App,
    tx: &mut Transaction<'_, Postgres>,
    roster_id: i64,
    upload_id: i64,
    payloads: &[Vec<u8>],
    keep_days: Option<i32>,
) -> ApiResult<()> {
    let rel = format!("raw/{roster_id}/{upload_id}.bin.gz");
    write_payloads(&app.cfg.data_dir.join(&rel), payloads)?;
    sqlx::query(
        "INSERT INTO raw_file (upload_id, path, keep_until)
         VALUES ($1, $2, CASE WHEN $3::integer IS NULL THEN NULL ELSE now() + make_interval(days => $3) END)",
    )
    .bind(upload_id)
    .bind(&rel)
    .bind(keep_days)
    .execute(&mut **tx)
    .await?;

    let expired: Vec<String> = sqlx::query_scalar(
        "DELETE FROM raw_file f USING upload u
         WHERE f.upload_id = u.id AND u.roster_id = $1 AND f.keep_until < now() AND f.upload_id <> $2
         RETURNING f.path",
    )
    .bind(roster_id)
    .bind(upload_id)
    .fetch_all(&mut **tx)
    .await?;
    for rel in expired {
        let _ = std::fs::remove_file(app.cfg.data_dir.join(rel));
    }
    Ok(())
}

/// `POST /api/device/unpair` (device): the app forgets its pairing; the token stops working.
pub async fn unpair(State(app): State<App>, device: Device) -> ApiResult<StatusCode> {
    sqlx::query("DELETE FROM device WHERE id = $1")
        .bind(device.id)
        .execute(&app.db)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A candidate roster: has the character, names shared with the list, steps, steps kept.
    fn r(name: bool, listed: i64, total: i64, kept: i64) -> Candidate {
        (1, 1, None, None, name, listed, total, kept)
    }

    #[test]
    fn a_login_goes_to_the_roster_of_its_character() {
        let main = r(false, 0, 3093, 300);
        let alt = r(true, 0, 316, 316);
        assert_eq!(pick(&[main.clone(), alt.clone()], true), Pick::Roster(1));
        // Its character is known there, but the login would wipe that roster: refused.
        assert_eq!(pick(&[r(true, 0, 3093, 316)], true), Pick::Mismatch(0));
        // A fresh roster's few steps never rule it out.
        assert_eq!(pick(&[r(true, 0, 5, 0)], true), Pick::Roster(0));
    }

    #[test]
    fn then_by_character_list_then_by_achievements() {
        assert_eq!(
            pick(&[r(false, 0, 3093, 3093), r(false, 3, 316, 316)], true),
            Pick::Roster(1)
        );
        // No names: the roster whose steps the login still shows, the biggest if several.
        let main = r(false, 0, 3093, 3090);
        let alt = r(false, 0, 316, 300);
        assert_eq!(pick(&[alt.clone(), main.clone()], true), Pick::Roster(1));
        // A new roster on another server of the same game account: no roster fits.
        assert_eq!(pick(&[r(false, 0, 3093, 250)], true), Pick::New);
        // A small roster is only matched by name.
        assert_eq!(pick(&[r(false, 0, 1, 1)], true), Pick::New);
        assert_eq!(pick(&[], true), Pick::New);
    }

    #[test]
    fn undecodable_logins_only_guess_a_single_roster() {
        assert_eq!(pick(&[r(false, 0, 3093, 0)], false), Pick::Roster(0));
        assert_eq!(
            pick(&[r(false, 0, 3093, 0), r(false, 0, 316, 0)], false),
            Pick::New
        );
    }

    #[test]
    fn dates_round_trip_through_text() {
        let d = GameDateTime {
            year: 2026,
            month: 12,
            day: 14,
            hour: 4,
            minute: 44,
            second: 18,
            millisecond: 755,
        };
        assert_eq!(date_text(&d), "2026-12-14 04:44:18.755");
        assert_eq!(parse_date(&date_text(&d)), Some(d));
    }
}
