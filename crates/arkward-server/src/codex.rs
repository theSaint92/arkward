//! `arkward-server import-codex [--force] [--seed <file.json>]`: the achievement catalog from
//! lostarkcodex. `--seed` takes known-good descriptions (loatools' hidden-achievements.json) for
//! achievements the catalog doesn't have yet, so a first import doesn't store codex's damaged texts.
//!
//! Run hourly. Each run first compares a cheap change signal (codex's latest news entry, the
//! size of its achievement list and a fingerprint of the list) with the last import and stops if
//! none moved. Otherwise it
//! reads the whole list (one request), then detail pages (description, sub-category, objective
//! lines) only where needed: achievements that are new or changed in the list, never read, plus
//! the [`REFRESH_PER_RUN`] longest unchecked of those older than [`REFRESH_AFTER_DAYS`] (sooner,
//! [`DAMAGED_RECHECK_DAYS`], for texts that look damaged, so codex's fixes arrive). `--force`
//! ignores the change signal and re-reads every damaged-looking page. It
//! downloads icons it doesn't have yet and writes everything in one transaction. One page a
//! second: codex is a fan site, and a full crawl of it is 2,300 pages.
//!
//! Guards, learned from the loatools crawler:
//! - codex sometimes answers with a loading page instead of data: the run is skipped, not failed;
//! - a list that fails its checks (empty names, missing icons, far fewer rows) aborts the run;
//! - since 2026-12 codex drops names the game inserts by reference ("Enter 's space", "Defeat") and
//!   leaves an empty "()": a damaged text never replaces a good stored one;
//! - icons are only downloaded when missing (codex re-encodes some files without changing them).

use std::collections::{BTreeSet, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use sqlx::PgPool;

const BASE: &str = "https://lostarkcodex.com";
const LIST_URL: &str = "https://lostarkcodex.com/query.php?a=achievements&l=us";
const HOME_URL: &str = "https://lostarkcodex.com/us/";
/// Pause between page requests, to stay a polite visitor.
const DELAY: Duration = Duration::from_secs(1);
/// Detail pages re-read per run on top of new and changed achievements.
const REFRESH_PER_RUN: usize = 100;
/// Details older than this are due for a re-read.
const REFRESH_AFTER_DAYS: i32 = 30;
/// Stored texts that look damaged are re-read this often, to pick up codex's fixes.
const DAMAGED_RECHECK_DAYS: i32 = 7;
/// A list this much smaller than the stored catalog is treated as broken, not as removals.
const MIN_LIST_SHARE: f64 = 0.9;

macro_rules! re {
    ($name:ident, $pat:expr) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new($pat).expect("valid regex"));
    };
}

re!(
    NEWS,
    r#"<div class="news_title">([\s\S]*?)</div>\s*<div class="news_text[^"]*">([\s\S]*?)</div>"#
);
re!(ICON, r#"src="/icons/([^"]+)""#);
re!(NAME, r#"<b><span[^>]*></span>([^<]+)</b>"#);
re!(GRADE, r#"\bitem_grade_(\d+)\b"#);
re!(VIRTUE, r#"title="(\w+)"[^>]*>\s*\+(\d+)"#);
re!(XP, r"(\d+)\s*XP");
re!(TAG, r"<[^>]+>");
re!(BR, r"(?i)<br\s*/?>");
re!(HR, r#"<hr class="tooltiphr">"#);
re!(OBJECT, r"\s*\(OBJECT #\d+\)");
// Codex's text for achievements it has no text for: "name_80000004", "obj_80000004_1".
re!(PLACEHOLDER, r"^(name|desc|obj)_\d+(_\d+)*$");
re!(EMPTY_PARENS, r"\s*\(\s*\)|\s*\($");
re!(GAP, r"\s{2,}");
re!(DANGLING_S, r"(^|\s)'s\b");
re!(DANGLING_END, r"\b(from|with|while|by|of|to|at|in|on)$");
re!(SINGLE_WORD, r"^\S+$");
// A step's reward line among the objectives, e.g. "(520 XP)".
re!(XP_LINE, r"^\(\d+ XP\)$");

/// Whether a text from codex lost a name the game inserts by reference.
pub fn looks_damaged(text: &str) -> bool {
    let t = text.trim();
    t.is_empty()
        || GAP.is_match(t)
        || DANGLING_S.is_match(t)
        || DANGLING_END.is_match(t)
        || SINGLE_WORD.is_match(t)
}

/// Like [`looks_damaged`] for an objective line: those are often short ("Senate", "Kill"), so
/// only a gap or a dangling 's counts.
pub fn objective_damaged(line: &str) -> bool {
    let t = line.trim();
    t.is_empty() || GAP.is_match(t) || DANGLING_S.is_match(t)
}

fn decode_entities(s: &str) -> String {
    let s = s
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ");
    // Numeric entities, then &amp; last so "&amp;lt;" stays "&lt;".
    let mut out = String::with_capacity(s.len());
    let mut rest = s.as_str();
    while let Some(i) = rest.find("&#") {
        out.push_str(&rest[..i]);
        let tail = &rest[i + 2..];
        match tail
            .find(';')
            .and_then(|j| Some((j, tail[..j].parse::<u32>().ok()?)))
        {
            Some((j, n)) if char::from_u32(n).is_some() => {
                out.push(char::from_u32(n).expect("checked"));
                rest = &tail[j + 1..];
            }
            _ => {
                out.push_str("&#");
                rest = tail;
            }
        }
    }
    out.push_str(rest);
    out.replace("&amp;", "&")
}

/// One line of codex text: tags removed, entities decoded, codex placeholders dropped. Inner
/// whitespace is kept as it is, so a gap left by a missing name stays visible to
/// [`looks_damaged`].
fn clean_line(html: &str) -> String {
    let t = decode_entities(&TAG.replace_all(html, ""));
    let t = OBJECT.replace_all(&t, "");
    let t = EMPTY_PARENS.replace_all(&t, "").trim().to_string();
    if PLACEHOLDER.is_match(&t) {
        String::new()
    } else {
        t
    }
}

/// One achievement from codex's list.
#[derive(Debug, Clone, PartialEq)]
pub struct ListEntry {
    pub id: i32,
    pub name: String,
    pub category: String,
    pub icon: Option<String>,
    pub virtue: Option<(String, i16)>,
    pub roster_xp: Option<i32>,
    /// 0 normal (grey hexagon in game), 1 uncommon (green), 2 rare (blue).
    pub grade: Option<i16>,
    /// Codex has no name for it yet, only a placeholder ("name_80000004"); `name` is empty.
    pub untitled: bool,
}

pub fn parse_list_row(row: &[serde_json::Value]) -> Option<ListEntry> {
    let text = |i: usize| row.get(i).and_then(|v| v.as_str()).unwrap_or("");
    let id = i32::try_from(row.first()?.as_i64()?).ok()?;
    let raw = NAME
        .captures(text(2))
        .map(|c| decode_entities(&TAG.replace_all(&c[1], "")))
        .unwrap_or_else(|| decode_entities(&TAG.replace_all(text(2), "")));
    let untitled = PLACEHOLDER.is_match(raw.trim());
    let name = clean_line(&raw);
    Some(ListEntry {
        id,
        name,
        category: clean_line(text(3)),
        icon: ICON.captures(text(1)).map(|c| c[1].to_string()),
        virtue: VIRTUE
            .captures(text(4))
            .and_then(|c| Some((c[1].to_string(), c[2].parse().ok()?))),
        roster_xp: XP.captures(text(5)).and_then(|c| c[1].parse().ok()),
        grade: GRADE.captures(text(2)).and_then(|c| c[1].parse().ok()),
        untitled,
    })
}

/// What an achievement's detail page adds to the list.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Details {
    pub subcategory: Option<String>,
    pub description: Option<String>,
    /// All goals, step after step.
    pub objectives: Vec<String>,
    /// The goals of each step. Codex ends every step but the last with its reward line
    /// ("(520 XP)"); a checklist within one step has none.
    pub steps: Vec<Vec<String>>,
}

pub fn parse_details(page: &str) -> Option<Details> {
    let start = page.find(r#"<td class="titles_cell">"#)?;
    let card = &page[start..];
    let card = &card[..card.find("</table>")?];
    let mut d = Details::default();

    // Title cell: "<span class=category_text>Achievement</span><br>Character > Class: X<br>..."
    let title_end = card.find("</td>")?;
    let lines: Vec<String> = BR
        .split(&card[..title_end])
        .map(clean_line)
        .filter(|l| !l.is_empty())
        .collect();
    d.subcategory = lines.get(1).cloned();

    // Then sections split by <hr>: description lines, objective lines (optional), "Reward:".
    let sections: Vec<&str> = HR.split(&card[title_end..]).skip(1).collect();
    let mut texts = sections
        .iter()
        .filter(|s| !clean_line(s).starts_with("Reward:"))
        .map(|s| {
            BR.split(s)
                .map(clean_line)
                .filter(|l| !l.is_empty())
                .collect::<Vec<_>>()
        });
    if let Some(desc) = texts.next() {
        // Codex repeats the description once per step, and puts the first step's reward
        // ("(520 XP)") there too.
        let mut seen = BTreeSet::new();
        let desc: Vec<String> = desc
            .into_iter()
            .filter(|l| !XP_LINE.is_match(l) && seen.insert(l.clone()))
            .collect();
        if !desc.is_empty() {
            d.description = Some(desc.join(" "));
        }
    }
    if let Some(obj) = texts.next() {
        let mut step: Vec<String> = Vec::new();
        for line in obj {
            if XP_LINE.is_match(&line) {
                if !step.is_empty() {
                    d.steps.push(std::mem::take(&mut step));
                }
            } else if !step.contains(&line) {
                step.push(line);
            }
        }
        if !step.is_empty() {
            d.steps.push(step);
        }
        d.objectives = d.steps.concat();
    }
    Some(d)
}

struct Log {
    file: Option<std::fs::File>,
}

impl Log {
    fn open(dir: &Path) -> Self {
        let _ = std::fs::create_dir_all(dir);
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("codex-import.log"))
            .ok();
        Log { file }
    }

    fn line(&mut self, msg: &str) {
        let now = time::OffsetDateTime::now_utc();
        let stamp = format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
            now.year(),
            u8::from(now.month()),
            now.day(),
            now.hour(),
            now.minute(),
            now.second()
        );
        println!("[{stamp}] {msg}");
        if let Some(f) = &mut self.file {
            let _ = writeln!(f, "[{stamp}] {msg}");
        }
    }
}

struct Stored {
    description: Option<String>,
    objectives: Vec<String>,
    /// What the list said last time: (name, category, icon).
    listed: Option<(String, String, Option<String>)>,
    /// Days since the detail page was read; None if never.
    details_age: Option<i32>,
}

/// Descriptions by id from a loatools `hidden-achievements.json`.
fn read_seed(path: &Path) -> Result<HashMap<i32, String>, String> {
    let v: serde_json::Value =
        serde_json::from_slice(&std::fs::read(path).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
    let list = v["achievements"]
        .as_array()
        .ok_or("seed: no achievements list")?;
    Ok(list
        .iter()
        .filter_map(|a| {
            let id = i32::try_from(a["id"].as_i64()?).ok()?;
            let d = a["description"].as_str()?.trim();
            (!looks_damaged(d)).then(|| (id, d.to_string()))
        })
        .collect())
}

/// FNV-1a: a stable fingerprint (unlike std's hasher, the same across Rust versions).
pub fn fingerprint(bytes: &[u8]) -> String {
    let h = bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{h:016x}")
}

pub async fn run(
    db: &PgPool,
    data_dir: &Path,
    force: bool,
    seed: Option<&Path>,
) -> Result<(), String> {
    let mut log = Log::open(&data_dir.join("logs"));
    let http = reqwest::Client::builder()
        .user_agent("Mozilla/5.0 (compatible; Arkward/0.1; +https://arkward.lol)")
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|e| e.to_string())?;
    let get = |url: String| {
        let http = http.clone();
        async move {
            let res = http.get(&url).send().await.map_err(|e| e.to_string())?;
            let status = res.status();
            let body = res.text().await.map_err(|e| e.to_string())?;
            if status.is_success() {
                Ok(body)
            } else {
                Err(format!("HTTP {status}"))
            }
        }
    };

    // Only one import at a time: a long one (all detail pages) may outlast the hourly cron.
    // The lock belongs to one connection and ends with it, so a crashed run can't leave it.
    let mut lock = db.acquire().await.map_err(|e| e.to_string())?;
    let locked: bool = sqlx::query_scalar("SELECT pg_try_advisory_lock(7461)")
        .fetch_one(&mut *lock)
        .await
        .map_err(|e| e.to_string())?;
    if !locked {
        log.line("Skipped: another import is still running.");
        return Ok(());
    }

    // 1. The change signal.
    let (home, list_text) = match tokio::try_join!(get(HOME_URL.into()), get(LIST_URL.into())) {
        Ok(x) => x,
        Err(e) => {
            log.line(&format!("Skipped: codex unreachable ({e})."));
            return Ok(());
        }
    };
    let Ok(list) = serde_json::from_str::<serde_json::Value>(&list_text) else {
        log.line(&format!(
            "Skipped: codex returned a page instead of data (starts with {:?}).",
            list_text.chars().take(40).collect::<String>()
        ));
        return Ok(());
    };
    let Some(rows) = list["aaData"].as_array() else {
        log.line("Skipped: codex data has no aaData list.");
        return Ok(());
    };
    let news = NEWS
        .captures(&home)
        .map(|c| format!("{} {}", clean_line(&c[1]), clean_line(&c[2])))
        .unwrap_or_default();
    let hash = fingerprint(list_text.as_bytes());
    let last: Option<(String, i32, String)> = sqlx::query_as(
        "SELECT news, list_count, list_hash FROM codex_import WHERE outcome = 'applied' ORDER BY id DESC LIMIT 1",
    )
    .fetch_optional(db)
    .await
    .map_err(|e| e.to_string())?;
    let count = rows.len() as i32;
    if !force && last.as_ref() == Some(&(news.clone(), count, hash.clone())) {
        log.line(&format!(
            "No change in news or achievement list (count {count})."
        ));
        return Ok(());
    }
    log.line(&match (&last, force) {
        (_, true) => format!("Forced import. Achievement count {count}."),
        (None, _) => format!("First import. Achievement count {count}."),
        (Some((n, c, h)), _) => format!(
            "Change detected: news {:?} -> {news:?}, achievement count {c} -> {count}{}.",
            n,
            if *h != hash {
                ", list contents changed"
            } else {
                ""
            }
        ),
    });
    let import_id: i32 = sqlx::query_scalar(
        "INSERT INTO codex_import (forced, news, list_count, list_hash, outcome) VALUES ($1, $2, $3, $4, 'running') RETURNING id",
    )
    .bind(force)
    .bind(&news)
    .bind(count)
    .bind(&hash)
    .fetch_one(db)
    .await
    .map_err(|e| e.to_string())?;
    let abort = |why: String| async move {
        let _ = sqlx::query(
            "UPDATE codex_import SET outcome = 'aborted', finished_at = now() WHERE id = $1",
        )
        .bind(import_id)
        .execute(db)
        .await;
        Err::<(), String>(why)
    };

    // 2. Parse and check the list before touching anything.
    let mut entries = Vec::with_capacity(rows.len());
    let mut problems = Vec::new();
    for row in rows {
        match row.as_array().and_then(|r| parse_list_row(r)) {
            Some(e) => {
                // A placeholder is codex saying it has no text: not a sign of a changed layout.
                if e.name.is_empty() && !e.untitled {
                    problems.push(format!("[{}] empty name", e.id));
                }
                if e.icon.is_none() {
                    problems.push(format!("[{}] {:?}: no icon", e.id, e.name));
                }
                if e.category.is_empty() {
                    problems.push(format!("[{}] {:?}: no category", e.id, e.name));
                }
                entries.push(e);
            }
            None => problems.push(format!("unreadable row {row}")),
        }
    }
    let stored_count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM achievement WHERE removed_at IS NULL")
            .fetch_one(db)
            .await
            .map_err(|e| e.to_string())?;
    // A few odd rows are codex's own gaps (one achievement has no name at all); many mean its
    // layout changed and the parser reads garbage.
    let shrunk = (entries.len() as f64) < stored_count as f64 * MIN_LIST_SHARE;
    if shrunk || problems.len() * 100 > rows.len() {
        if shrunk {
            problems.push(format!(
                "list has {} achievements, the catalog {stored_count}",
                entries.len()
            ));
        }
        log.line(&format!(
            "ABORTED: {} problem(s) in codex's list; codex may have changed its layout. Nothing written.",
            problems.len()
        ));
        for p in problems.iter().take(25) {
            log.line(&format!("  ! {p}"));
        }
        return abort("codex list failed its checks".into()).await;
    }
    for p in &problems {
        log.line(&format!("  ! {p} (imported as far as readable)"));
    }

    // 3. Detail pages.
    type StoredRow = (
        i32,
        Option<String>,
        Vec<String>,
        String,
        String,
        Option<String>,
        Option<i32>,
    );
    let stored: HashMap<i32, Stored> = sqlx::query_as::<_, StoredRow>(
        "SELECT id, description, objectives, name, category, icon,
                -- Rows read before steps were stored count as never read.
                CASE WHEN steps IS NOT NULL THEN (extract(epoch FROM now() - details_at) / 86400)::int END
         FROM achievement",
    )
    .fetch_all(db)
    .await
    .map_err(|e| e.to_string())?
    .into_iter()
    .map(|(id, description, objectives, name, category, icon, age)| {
        (
            id,
            Stored {
                description,
                objectives,
                listed: Some((name, category, icon)),
                details_age: age,
            },
        )
    })
    .collect();
    let mut stored = stored;
    if let Some(path) = seed {
        let mut used = 0;
        for (id, d) in read_seed(path)? {
            stored.entry(id).or_insert_with(|| {
                used += 1;
                Stored {
                    description: Some(d),
                    objectives: Vec::new(),
                    listed: None,
                    details_age: None,
                }
            });
        }
        log.line(&format!(
            "Seed: {used} known-good descriptions for achievements not in the catalog yet."
        ));
    }
    // Which detail pages to read: new, changed in the list, or never read; then the oldest ones.
    let mut due: Vec<&ListEntry> = Vec::new();
    let mut stale: Vec<(i32, &ListEntry)> = Vec::new();
    for e in &entries {
        let old = stored.get(&e.id);
        let listed = old.and_then(|o| o.listed.as_ref());
        let changed = listed.is_none_or(|(name, category, icon)| {
            (name != &e.name && !e.name.is_empty()) || category != &e.category || icon != &e.icon
        });
        let damaged = old.is_some_and(|o| {
            o.description.as_deref().is_some_and(looks_damaged)
                || o.objectives.iter().any(|l| objective_damaged(l))
        });
        match old.and_then(|o| o.details_age) {
            _ if changed => due.push(e),
            None => due.push(e),
            Some(_) if damaged && force => due.push(e),
            // Damaged texts first in the re-check queue: codex is fixing them.
            Some(age) if damaged && age >= DAMAGED_RECHECK_DAYS => stale.push((age + 10_000, e)),
            Some(age) if age >= REFRESH_AFTER_DAYS => stale.push((age, e)),
            Some(_) => {}
        }
    }
    stale.sort_by_key(|(age, _)| std::cmp::Reverse(*age));
    let refresh = stale.len().min(REFRESH_PER_RUN);
    due.extend(stale.into_iter().take(REFRESH_PER_RUN).map(|(_, e)| e));
    log.line(&format!(
        "Detail pages to read: {} ({} new, changed or damaged, {refresh} due for a re-check).",
        due.len(),
        due.len() - refresh
    ));

    let mut details: HashMap<i32, Details> = HashMap::new();
    let mut failed = 0usize;
    let mut kept = Vec::new();
    for (i, e) in due.iter().enumerate() {
        if i > 0 && i % 250 == 0 {
            println!("  … {i}/{} detail pages", due.len());
        }
        let page = get(format!("{BASE}/us/achievement/{}/", e.id)).await;
        tokio::time::sleep(DELAY).await;
        let Some(mut d) = page.ok().as_deref().and_then(parse_details) else {
            failed += 1;
            continue;
        };
        if let Some(old) = stored.get(&e.id) {
            let new_bad = d.description.as_deref().is_some_and(looks_damaged);
            let old_good = old
                .description
                .as_deref()
                .is_some_and(|t| !looks_damaged(t));
            if new_bad && old_good {
                kept.push(format!(
                    "[{}] {:?}: description {:?}",
                    e.id,
                    e.name,
                    d.description.as_deref().unwrap_or("")
                ));
                d.description = old.description.clone();
            }
            let obj_bad = d.objectives.iter().any(|o| objective_damaged(o));
            let old_obj_good =
                !old.objectives.is_empty() && !old.objectives.iter().any(|o| objective_damaged(o));
            // Keep the old texts but the new step layout (old rows have none), when they fit it.
            if obj_bad && old_obj_good && old.objectives.len() == d.objectives.len() {
                kept.push(format!("[{}] {:?}: objectives", e.id, e.name));
                let mut lines = old.objectives.iter().cloned();
                for step in &mut d.steps {
                    for line in step.iter_mut() {
                        *line = lines.next().unwrap_or_default();
                    }
                }
                d.objectives = old.objectives.clone();
            }
        }
        details.insert(e.id, d);
    }
    if failed * 20 > due.len() {
        log.line(&format!(
            "ABORTED: {failed} of {} detail pages could not be read. Nothing written.",
            due.len()
        ));
        return abort("too many detail pages failed".into()).await;
    }

    // 4. Icons: only the ones not on disk yet.
    let icon_dir = data_dir.join("icons/achievements");
    std::fs::create_dir_all(&icon_dir).map_err(|e| e.to_string())?;
    let mut new_icons = 0;
    let wanted: BTreeSet<&str> = entries.iter().filter_map(|e| e.icon.as_deref()).collect();
    for icon in wanted {
        let Some(path) = safe_icon_path(&icon_dir, icon) else {
            continue;
        };
        if path.exists() {
            continue;
        }
        let res = http.get(format!("{BASE}/icons/{icon}")).send().await;
        tokio::time::sleep(DELAY).await;
        match res {
            Ok(r) if r.status().is_success() => {
                if let Ok(bytes) = r.bytes().await {
                    if std::fs::write(&path, &bytes).is_ok() {
                        new_icons += 1;
                    }
                }
            }
            _ => log.line(&format!("  icon {icon}: download failed")),
        }
    }

    // 5. Write everything in one transaction.
    let mut tx = db.begin().await.map_err(|e| e.to_string())?;
    let (mut added, mut updated) = (0, 0);
    for (order, e) in entries.iter().enumerate() {
        let d = details.get(&e.id);
        let (inserted,): (bool,) = sqlx::query_as(
            r#"INSERT INTO achievement (id, name, category, subcategory, icon, description, objectives,
                   virtue, virtue_value, roster_xp, list_order, details_at, removed_at, updated_at, grade, steps)
               VALUES ($1, $2, $3, $4, $5, $6, COALESCE($7, '{}'), $8, $9, $10, $11,
                       CASE WHEN $12 THEN now() END, NULL, now(), $13, $14)
               ON CONFLICT (id) DO UPDATE SET
                   name = CASE WHEN EXCLUDED.name = '' AND achievement.name !~ '^(name|desc|obj)_[0-9_]+$'
                                THEN achievement.name ELSE EXCLUDED.name END,
                   category = EXCLUDED.category, icon = COALESCE(EXCLUDED.icon, achievement.icon),
                   virtue = EXCLUDED.virtue, virtue_value = EXCLUDED.virtue_value,
                   roster_xp = EXCLUDED.roster_xp, list_order = EXCLUDED.list_order, removed_at = NULL,
                   grade = EXCLUDED.grade,
                   subcategory = CASE WHEN $12 THEN EXCLUDED.subcategory ELSE achievement.subcategory END,
                   description = CASE WHEN $12 THEN EXCLUDED.description ELSE achievement.description END,
                   objectives = CASE WHEN $12 THEN EXCLUDED.objectives ELSE achievement.objectives END,
                   steps = CASE WHEN $12 THEN EXCLUDED.steps ELSE achievement.steps END,
                   details_at = CASE WHEN $12 THEN now() ELSE achievement.details_at END,
                   updated_at = CASE WHEN (achievement.name, achievement.category, achievement.icon,
                                           achievement.description, achievement.objectives, achievement.removed_at)
                                     IS DISTINCT FROM (EXCLUDED.name, EXCLUDED.category, EXCLUDED.icon,
                                           CASE WHEN $12 THEN EXCLUDED.description ELSE achievement.description END,
                                           CASE WHEN $12 THEN EXCLUDED.objectives ELSE achievement.objectives END, NULL)
                                     THEN now() ELSE achievement.updated_at END
               RETURNING (xmax = 0)"#,
        )
        .bind(e.id)
        .bind(&e.name)
        .bind(&e.category)
        .bind(d.and_then(|d| d.subcategory.clone()))
        .bind(&e.icon)
        .bind(d.and_then(|d| d.description.clone()))
        .bind(d.map(|d| d.objectives.clone()))
        .bind(e.virtue.as_ref().map(|v| v.0.clone()))
        .bind(e.virtue.as_ref().map(|v| v.1))
        .bind(e.roster_xp)
        .bind(order as i32)
        .bind(d.is_some())
        .bind(e.grade)
        .bind(d.map(|d| serde_json::json!(d.steps)))
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
        if inserted {
            added += 1;
        } else {
            updated += 1;
        }
    }
    let ids: Vec<i32> = entries.iter().map(|e| e.id).collect();
    let removed: Vec<(i32, String)> = sqlx::query_as(
        "UPDATE achievement SET removed_at = now() WHERE removed_at IS NULL AND NOT (id = ANY($1)) RETURNING id, name",
    )
    .bind(&ids)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;
    sqlx::query(
        "UPDATE codex_import SET outcome = 'applied', finished_at = now(), added = $2, updated = $3, removed = $4, kept = $5 WHERE id = $1",
    )
    .bind(import_id)
    .bind(added)
    .bind(updated)
    .bind(removed.len() as i32)
    .bind(kept.len() as i32)
    .execute(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;
    tx.commit().await.map_err(|e| e.to_string())?;

    log.line(&format!(
        "Applied: {added} added, {updated} refreshed, {} removed, {new_icons} new icons, {failed} detail pages unreadable (old details kept), {} damaged texts not taken over.",
        removed.len(),
        kept.len()
    ));
    for k in &kept {
        log.line(&format!("  KEPT {k}"));
    }
    for (id, name) in &removed {
        log.line(&format!("  REMOVED [{id}] {name:?}"));
    }
    Ok(())
}

/// The icon's path under `dir`, if its name is a plain file name (codex data is not trusted).
fn safe_icon_path(dir: &Path, name: &str) -> Option<PathBuf> {
    let ok = !name.is_empty()
        && name.len() < 100
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        && !name.starts_with('.');
    ok.then(|| dir.join(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn damaged_texts() {
        for bad in [
            "Enter 's space",
            "Ring the bell while  is staggered",
            "Use Allied Forces Skills during specific patterns from",
            "First Encounter with",
            "Defeat",
            "",
        ] {
            assert!(looks_damaged(bad), "{bad:?}");
        }
        for good in [
            "Listen to Sarta's Dream and Cheer Him On",
            "Stagger Brelshaza during specific patterns without getting hit",
            "Read all of Petrania's Daybreak",
            "Use Black Mist 100 times",
        ] {
            assert!(!looks_damaged(good), "{good:?}");
        }
    }

    #[test]
    fn cleans_codex_placeholders() {
        assert_eq!(
            clean_line("Take a peek at Armen's destiny ()"),
            "Take a peek at Armen's destiny"
        );
        assert_eq!(clean_line("Feel Armen's pain ("), "Feel Armen's pain");
        assert_eq!(clean_line("Do it (OBJECT #12) now"), "Do it now");
        assert_eq!(clean_line("Caliligos&#39;s &amp; co"), "Caliligos's & co");
        assert_eq!(clean_line("name_80000004"), "");
        assert_eq!(clean_line("obj_80000004_1"), "");
    }

    #[test]
    fn parses_list_row() {
        let row: Vec<serde_json::Value> = serde_json::from_str(
            r#"[6043008, "<div><a href=\"/us/achievement/6043008/\">[img src=\"/icons/achieve_14_58.webp\" alt=\"icon\"]</a></div>",
                "<a href=\"/us/achievement/6043008/\" class=\"qtooltip item_grade_0\"><b><span></span>Caliligos's Trial</b></a>",
                "Achievements",
                "<img src=\"/images/icon_tendency_1.webp\" class=\"qtooltip\" title=\"Wisdom\" width=\"24px\"> +3",
                "<div>...</div>520 XP", "[1]"]"#,
        )
        .unwrap();
        assert_eq!(
            parse_list_row(&row),
            Some(ListEntry {
                id: 6043008,
                name: "Caliligos's Trial".into(),
                category: "Achievements".into(),
                icon: Some("achieve_14_58.webp".into()),
                virtue: Some(("Wisdom".into(), 3)),
                roster_xp: Some(520),
                grade: Some(0),
                untitled: false,
            })
        );
        let mut placeholder = row.clone();
        placeholder[2] = serde_json::json!("<a href=\"/us/achievement/80000004/\" class=\"qtooltip item_grade_0\"><b><span></span>name_80000004</b></a>");
        let e = parse_list_row(&placeholder).unwrap();
        assert!(e.untitled && e.name.is_empty());
    }

    #[test]
    fn parses_detail_page() {
        let page = r#"<div class="card-body"><table><tr><td colspan="2"><tr><td class="icon_cell"><img src="/icons/x.webp"></td><td class="titles_cell">
<span class="category_text">Achievement</span><br>Character > Class: Assassin<br></td></tr>
<tr><td colspan="2">
<hr class="tooltiphr">
Use the following Reaper skills<br>Use the following Reaper skills<br> (520 XP)
<hr class="tooltiphr">Use Distortion 100 times<br>Use Black Mist 100 times<br>
<hr class="tooltiphr">Reward:
<br><div>520</div> - Roster XP
</td></tr></table></div>"#;
        assert_eq!(
            parse_details(page),
            Some(Details {
                subcategory: Some("Character > Class: Assassin".into()),
                description: Some("Use the following Reaper skills".into()),
                objectives: vec![
                    "Use Distortion 100 times".into(),
                    "Use Black Mist 100 times".into()
                ],
                steps: vec![vec![
                    "Use Distortion 100 times".into(),
                    "Use Black Mist 100 times".into()
                ]],
            })
        );
        // Steps are separated by their reward line; the last one has none.
        let steps = page.replace(
            "Use Distortion 100 times<br>Use Black Mist",
            "Register 10<br> (520 XP)<br>Register 100<br> (520 XP)<br>Register 1,000<br>Use Black Mist",
        );
        let d = parse_details(&steps).unwrap();
        assert_eq!(
            d.steps,
            vec![
                vec!["Register 10".to_string()],
                vec!["Register 100".to_string()],
                vec![
                    "Register 1,000".to_string(),
                    "Use Black Mist 100 times".to_string()
                ]
            ]
        );
    }

    #[test]
    fn icon_names_stay_inside_the_folder() {
        let d = Path::new("/data/icons");
        assert!(safe_icon_path(d, "achieve_14_58.webp").is_some());
        assert!(safe_icon_path(d, "../etc/passwd").is_none());
        assert!(safe_icon_path(d, "a/b.webp").is_none());
    }
}

/// Real codex pages (not in the repo): `ARKWARD_TEST_CODEX_PAGES=dir cargo test -p arkward-server
/// codex_pages -- --nocapture` parses every `a<id>.html` in `dir` and prints the result.
#[cfg(test)]
#[test]
fn codex_pages() {
    let Ok(dir) = std::env::var("ARKWARD_TEST_CODEX_PAGES") else {
        return;
    };
    for f in std::fs::read_dir(dir).unwrap().flatten() {
        let name = f.file_name().to_string_lossy().to_string();
        if name.starts_with('a') && name.ends_with(".html") {
            let d = parse_details(&std::fs::read_to_string(f.path()).unwrap());
            println!("{name}: {d:?}");
        }
    }
}
