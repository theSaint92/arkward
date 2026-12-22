//! The public leaderboard: rosters by achievement points, counted the way their pages count them.
//!
//! An achievement gives 20 / 30 / 50 points by grade once fully completed; Legacy ones and the
//! Chronicle statistics give none, and achievements not in the game count for nothing (the
//! roster page's default). "Fully completed" follows the page: every step codex lists done (its
//! parallel goals counted as one step) and none in progress.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use axum::extract::State;
use axum::Json;
use regex::Regex;
use serde_json::{json, Value};

use crate::util::{ApiResult, App};

const POINTS: [i64; 3] = [20, 30, 50];

/// What one achievement is worth and how many steps make it complete.
struct Scoring {
    points: i64,
    /// From codex's step list; `None` when codex has none.
    steps: Option<usize>,
}

/// How many steps the game counts, from codex's goals per step. Codex gives parallel goals of
/// one step (same numbers, different texts: "horns / chin / tail 5 times") a step each.
pub(crate) fn step_count(steps: &[Vec<String>]) -> usize {
    static NUM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\d[\d,]*").expect("valid"));
    if steps.len() > 1 {
        let nums: Vec<String> = steps
            .iter()
            .map(|g| {
                NUM.find_iter(&g.join(" "))
                    .map(|m| m.as_str())
                    .collect::<Vec<_>>()
                    .join("|")
            })
            .collect();
        let texts: HashSet<String> = steps.iter().map(|g| g.join("|")).collect();
        if !nums[0].is_empty() && nums.iter().all(|n| *n == nums[0]) && texts.len() == steps.len() {
            return 1;
        }
    }
    steps.len()
}

fn scoring(category: &str, grade: Option<i16>, steps: Option<Value>) -> Scoring {
    let points = if category == "Legacy" || category == "Chronicle" {
        0
    } else {
        grade
            .and_then(|g| POINTS.get(usize::try_from(g).ok()?).copied())
            .unwrap_or(0)
    };
    let steps = steps
        .and_then(|v| serde_json::from_value::<Vec<Vec<String>>>(v).ok())
        .filter(|s| !s.is_empty())
        .map(|s| step_count(&s));
    Scoring { points, steps }
}

/// `GET /api/leaderboard`: every listed roster with its points and completed achievements,
/// best first.
pub async fn leaderboard(State(app): State<App>) -> ApiResult<Json<Value>> {
    let catalog: Vec<(i32, String, Option<i16>, Option<Value>)> = sqlx::query_as(
        "SELECT a.id, a.category, a.grade, a.steps FROM achievement a
         LEFT JOIN achievement_note n ON n.id = a.id
         WHERE a.removed_at IS NULL AND a.id < 80000000 AND a.category NOT IN ('Legacy', 'Chronicle')
           AND n.kind IS DISTINCT FROM 'not_in_game'",
    )
    .fetch_all(&app.db)
    .await?;
    let catalog: HashMap<i32, Scoring> = catalog
        .into_iter()
        .map(|(id, category, grade, steps)| (id, scoring(&category, grade, steps)))
        .collect();

    let rosters: Vec<(i64, Option<String>, i64, Option<String>)> = sqlx::query_as(&format!(
        "SELECT r.id,
                COALESCE(r.main_character,
                         (SELECT c.name FROM roster_character c WHERE c.roster_id = r.id
                          ORDER BY c.last_seen_at DESC LIMIT 1)),
                (SELECT count(DISTINCT c.name) FROM roster_character c WHERE c.roster_id = r.id),
                (SELECT {} FROM diff d WHERE d.roster_id = r.id AND d.seq = r.head_seq)
         FROM roster r WHERE r.listed AND r.head_seq IS NOT NULL",
        crate::site::utc("d.created_at")
    ))
    .fetch_all(&app.db)
    .await?;
    let steps: Vec<(i64, i32, i64)> = sqlx::query_as(
        "SELECT s.roster_id, s.achievement_id, count(*) FROM roster_step s
         JOIN roster r ON r.id = s.roster_id WHERE r.listed GROUP BY 1, 2",
    )
    .fetch_all(&app.db)
    .await?;
    let open: HashSet<(i64, i32)> = sqlx::query_as::<_, (i64, i32)>(
        "SELECT DISTINCT p.roster_id, p.achievement_id FROM roster_progress p
         JOIN roster r ON r.id = p.roster_id WHERE r.listed",
    )
    .fetch_all(&app.db)
    .await?
    .into_iter()
    .collect();

    // roster -> (points, complete)
    let mut score: HashMap<i64, (i64, i64)> = HashMap::new();
    for (roster, id, done) in steps {
        let Some(s) = catalog.get(&id) else { continue };
        let complete =
            !open.contains(&(roster, id)) && s.steps.map_or(done > 0, |n| done as usize >= n);
        if complete {
            let e = score.entry(roster).or_default();
            e.0 += s.points;
            e.1 += 1;
        }
    }
    let mut list: Vec<(i64, i64, Value)> = rosters
        .into_iter()
        .map(|(id, main, characters, updated_at)| {
            let (points, complete) = score.get(&id).copied().unwrap_or_default();
            let row = json!({ "id": id, "main": main, "characters": characters,
                "points": points, "complete": complete, "updated_at": updated_at });
            (points, complete, row)
        })
        .collect();
    list.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
    Ok(Json(json!({
        "rosters": list.into_iter().map(|(_, _, r)| r).collect::<Vec<_>>(),
        "achievements": catalog.len(),
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn goals(steps: &[&[&str]]) -> Vec<Vec<String>> {
        steps
            .iter()
            .map(|g| g.iter().map(|s| s.to_string()).collect())
            .collect()
    }

    #[test]
    fn parallel_goals_are_one_step() {
        let parallel = goals(&[
            &["Destroy Veorix's horns 5 times"],
            &["Destroy Veorix's chin 5 times"],
            &["Destroy Veorix's tail 5 times"],
        ]);
        assert_eq!(step_count(&parallel), 1);
        let ladder = goals(&[&["Defeat 10"], &["Defeat 100"], &["Defeat 1,000"]]);
        assert_eq!(step_count(&ladder), 3);
        let named = goals(&[&["Rapport: Amicable"], &["Rapport: Trusted"]]);
        assert_eq!(step_count(&named), 2);
    }

    #[test]
    fn points_by_grade_none_for_legacy() {
        assert_eq!(scoring("Adventure", Some(2), None).points, 50);
        assert_eq!(scoring("Legacy", Some(2), None).points, 0);
        assert_eq!(scoring("Raid", None, None).points, 0);
    }
}
