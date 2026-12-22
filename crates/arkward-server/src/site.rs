//! What the website reads: the achievement catalog, public roster pages, and the logged-in
//! player's own rosters (picking a main, leaderboard listing, deleting one, in Settings).

use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::auth::Account;
use crate::util::{ApiError, ApiResult, App};

type CatalogRow = (
    i32,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Vec<String>,
    Option<i32>,
    Option<i16>,
    Option<Value>,
    Option<String>,
    Option<String>,
);

/// `GET /api/catalog`: every achievement codex knows (removed ones left out); ones the game
/// doesn't have carry `not_in_game`, ones nobody can earn right now `unobtainable`, each with
/// the reason. The same for everyone; browsers keep it but ask each time whether it changed (ETag), so an import or
/// a new server shows up on the next page load.
pub async fn catalog(State(app): State<App>, headers: HeaderMap) -> ApiResult<Response> {
    let rows: Vec<CatalogRow> = sqlx::query_as(
        "SELECT a.id, a.name, a.category, a.subcategory, a.icon, a.description, a.objectives,
                a.roster_xp, a.grade, a.steps, n.kind, n.reason
         FROM achievement a LEFT JOIN achievement_note n ON n.id = a.id
         WHERE a.removed_at IS NULL ORDER BY a.list_order",
    )
    .fetch_all(&app.db)
    .await?;
    let list: Vec<Value> = rows
        .into_iter()
        .map(
            |(id, name, category, sub, icon, desc, objectives, xp, grade, steps, kind, reason)| {
                let note = |k: &str| reason.clone().filter(|_| kind.as_deref() == Some(k));
                json!({ "id": id, "name": name, "category": category, "subcategory": sub,
                    "icon": icon, "description": desc, "objectives": objectives, "xp": xp,
                    "grade": grade, "steps": steps, "not_in_game": note("not_in_game"),
                    "unobtainable": note("unobtainable") })
            },
        )
        .collect();
    let body = serde_json::to_vec(&json!({ "achievements": list }))
        .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "catalog"))?;
    let etag = format!("\"{}\"", crate::codex::fingerprint(&body));
    let cache = [
        (header::CACHE_CONTROL, "no-cache".to_string()),
        (header::ETAG, etag.clone()),
    ];
    let unchanged = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.split(',')
                .any(|t| t.trim().trim_start_matches("W/").replace("-gzip\"", "\"") == etag)
        });
    if unchanged {
        return Ok((StatusCode::NOT_MODIFIED, cache).into_response());
    }
    Ok((
        cache,
        [(header::CONTENT_TYPE, "application/json".to_string())],
        body,
    )
        .into_response())
}

const TIME: &str = r#"to_char(%s AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"')"#;

pub(crate) fn utc(col: &str) -> String {
    TIME.replace("%s", col)
}

/// `GET /api/rosters/{key}`: a roster's public page: its characters, when it was last updated,
/// and its current state (completed steps with dates, counters of steps in progress). The key is
/// the roster's number or any of its characters' names (any case); a name seen on more than one
/// roster (another region, a character moved) means the roster it was last seen on.
pub async fn roster(State(app): State<App>, Path(key): Path<String>) -> ApiResult<Json<Value>> {
    let id = match key.parse::<i64>() {
        Ok(id) => id,
        Err(_) => {
            let found: Option<(i64,)> = sqlx::query_as(
                "SELECT roster_id FROM roster_character WHERE lower(name) = lower($1)
                 ORDER BY last_seen_at DESC LIMIT 1",
            )
            .bind(&key)
            .fetch_optional(&app.db)
            .await?;
            found
                .ok_or(ApiError(StatusCode::NOT_FOUND, "no such roster"))?
                .0
        }
    };
    let head: Option<(Option<String>,)> = sqlx::query_as(&format!(
        "SELECT (SELECT {} FROM diff d WHERE d.roster_id = r.id AND d.seq = r.head_seq)
         FROM roster r WHERE r.id = $1",
        utc("d.created_at")
    ))
    .bind(id)
    .fetch_optional(&app.db)
    .await?;
    let Some((updated_at,)) = head else {
        return Err(ApiError(StatusCode::NOT_FOUND, "no such roster"));
    };
    let characters: Vec<(String,)> = sqlx::query_as(
        // The main first, then the most recently seen.
        "SELECT c.name FROM roster_character c JOIN roster r ON r.id = c.roster_id
         WHERE c.roster_id = $1 GROUP BY c.name, r.main_character
         ORDER BY (c.name = r.main_character) IS TRUE DESC, max(c.last_seen_at) DESC, c.name",
    )
    .bind(id)
    .fetch_all(&app.db)
    .await?;
    // Completed steps: [achievement, step, "YYYY-MM-DD HH:MM"]; the game's own clock, no zone.
    let steps: Vec<(i32, i16, String)> = sqlx::query_as(
        "SELECT achievement_id, step, to_char(completed_at, 'YYYY-MM-DD HH24:MI')
         FROM roster_step WHERE roster_id = $1 ORDER BY achievement_id, step",
    )
    .bind(id)
    .fetch_all(&app.db)
    .await?;
    let progress: Vec<(i32, i16, Vec<i64>)> = sqlx::query_as(
        r#"SELECT achievement_id, step, "values" FROM roster_progress WHERE roster_id = $1 ORDER BY achievement_id, step"#,
    )
    .bind(id)
    .fetch_all(&app.db)
    .await?;
    Ok(Json(json!({
        "id": id,
        "characters": characters.into_iter().map(|c| c.0).collect::<Vec<_>>(),
        "updated_at": updated_at,
        "steps": steps.into_iter().map(|(a, s, d)| json!([a, s, d])).collect::<Vec<_>>(),
        "progress": progress.into_iter().map(|(a, s, v)| json!([a, s, v])).collect::<Vec<_>>(),
    })))
}

/// id, characters (main first), completed steps, last upload, main, main picked by the owner,
/// on the leaderboard.
type MyRoster = (
    i64,
    Vec<String>,
    i64,
    Option<String>,
    Option<String>,
    bool,
    bool,
);

/// `GET /api/me/rosters`: the logged-in player's rosters.
pub async fn my_rosters(State(app): State<App>, account: Account) -> ApiResult<Json<Value>> {
    let rows: Vec<MyRoster> = sqlx::query_as(&format!(
        "SELECT r.id,
                COALESCE((SELECT array_agg(x.name ORDER BY (x.name = r.main_character) IS TRUE DESC, x.name)
                          FROM (SELECT DISTINCT c.name FROM roster_character c WHERE c.roster_id = r.id) x), '{{}}'),
                (SELECT count(*) FROM roster_step s WHERE s.roster_id = r.id),
                (SELECT {} FROM upload u WHERE u.roster_id = r.id),
                r.main_character, r.main_locked, r.listed
         FROM roster r WHERE r.account_id = $1 ORDER BY r.id",
        utc("max(u.received_at)")
    ))
    .bind(account.id)
    .fetch_all(&app.db)
    .await?;
    let list: Vec<Value> = rows
        .into_iter()
        .map(
            |(id, characters, steps, last_upload, main, main_locked, listed)| {
                json!({ "id": id, "characters": characters, "completed_steps": steps,
                "last_upload_at": last_upload, "main": main, "main_chosen": main_locked,
                "listed": listed })
            },
        )
        .collect();
    Ok(Json(json!({ "rosters": list })))
}

#[derive(Deserialize)]
pub struct RemoveCharacter {
    name: String,
}

/// `POST /api/me/rosters/{id}/characters/remove`: the owner takes a character off a roster (a
/// deleted or renamed one: uploads only ever add characters). It comes back if the game lists
/// it again.
pub async fn remove_character(
    State(app): State<App>,
    account: Account,
    Path(id): Path<i64>,
    Json(body): Json<RemoveCharacter>,
) -> ApiResult<StatusCode> {
    let done = sqlx::query(
        "DELETE FROM roster_character c USING roster r
         WHERE c.roster_id = r.id AND r.id = $1 AND r.account_id = $2 AND c.name = $3",
    )
    .bind(id)
    .bind(account.id)
    .bind(&body.name)
    .execute(&app.db)
    .await?;
    if done.rows_affected() == 0 {
        return Err(ApiError(
            StatusCode::NOT_FOUND,
            "no such character on your rosters",
        ));
    }
    sqlx::query(
        "UPDATE roster SET main_character = NULL, list_len = 0, main_locked = false
         WHERE id = $1 AND main_character = $2",
    )
    .bind(id)
    .bind(&body.name)
    .execute(&app.db)
    .await?;
    tracing::info!(roster = id, "character removed by the owner on the website");
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct RosterSettings {
    /// The main character: one of the roster's, or `null` to let uploads pick it again (the
    /// first of the longest character list). Absent: unchanged.
    #[serde(default, deserialize_with = "some")]
    main: Option<Option<String>>,
    /// Shown on the leaderboard.
    listed: Option<bool>,
}

/// Tells an absent field (`None`) from an explicit `null` (`Some(None)`).
fn some<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<String>>, D::Error> {
    Option::<String>::deserialize(d).map(Some)
}

/// `POST /api/me/rosters/{id}/settings`: the owner picks the roster's main character (shown on
/// the leaderboard and first on its page) and whether it is on the leaderboard.
pub async fn roster_settings(
    State(app): State<App>,
    account: Account,
    Path(id): Path<i64>,
    Json(body): Json<RosterSettings>,
) -> ApiResult<StatusCode> {
    let mut tx = app.db.begin().await?;
    let mine: Option<i64> =
        sqlx::query_scalar("SELECT id FROM roster WHERE id = $1 AND account_id = $2 FOR UPDATE")
            .bind(id)
            .bind(account.id)
            .fetch_optional(&mut *tx)
            .await?;
    if mine.is_none() {
        return Err(ApiError(StatusCode::NOT_FOUND, "no such roster"));
    }
    match body.main {
        Some(Some(name)) => {
            let known: Option<String> = sqlx::query_scalar(
                "SELECT name FROM roster_character WHERE roster_id = $1 AND name = $2 LIMIT 1",
            )
            .bind(id)
            .bind(&name)
            .fetch_optional(&mut *tx)
            .await?;
            if known.is_none() {
                return Err(ApiError(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "that character isn't on this roster",
                ));
            }
            sqlx::query("UPDATE roster SET main_character = $2, main_locked = true WHERE id = $1")
                .bind(id)
                .bind(&name)
                .execute(&mut *tx)
                .await?;
        }
        Some(None) => {
            sqlx::query("UPDATE roster SET main_locked = false, list_len = 0 WHERE id = $1")
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        None => {}
    }
    if let Some(listed) = body.listed {
        sqlx::query("UPDATE roster SET listed = $2 WHERE id = $1")
            .bind(id)
            .bind(listed)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct DeleteBody {
    /// The player types the roster's id to confirm; a stray click can't delete anything.
    confirm: i64,
}

/// `POST /api/me/rosters/{id}/delete`: deletes the roster and everything stored about it. A PC
/// that still has the roster switched on uploads it again at its next login, as a new roster.
pub async fn delete_roster(
    State(app): State<App>,
    account: Account,
    Path(id): Path<i64>,
    Json(body): Json<DeleteBody>,
) -> ApiResult<StatusCode> {
    if body.confirm != id {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "confirmation doesn't match",
        ));
    }
    let gone: Option<i64> =
        sqlx::query_scalar("DELETE FROM roster WHERE id = $1 AND account_id = $2 RETURNING id")
            .bind(id)
            .bind(account.id)
            .fetch_optional(&app.db)
            .await?;
    match gone {
        Some(id) => {
            let _ = std::fs::remove_dir_all(app.cfg.data_dir.join(format!("raw/{id}")));
            tracing::info!(roster = id, "roster deleted by its owner on the website");
            Ok(StatusCode::NO_CONTENT)
        }
        None => Err(ApiError(StatusCode::NOT_FOUND, "no such roster")),
    }
}
