//! What the website reads: the achievement catalog, public roster pages, and the logged-in
//! player's own rosters (with deleting one, in Settings).

use axum::extract::{Path, State};
use axum::http::{header, StatusCode};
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
);

/// `GET /api/catalog`: every achievement codex knows (removed ones left out). The same for
/// everyone, so browsers cache it for an hour.
pub async fn catalog(State(app): State<App>) -> ApiResult<Response> {
    let rows: Vec<CatalogRow> = sqlx::query_as(
        "SELECT id, name, category, subcategory, icon, description, objectives, roster_xp, grade
         FROM achievement WHERE removed_at IS NULL ORDER BY list_order",
    )
    .fetch_all(&app.db)
    .await?;
    let list: Vec<Value> = rows
        .into_iter()
        .map(
            |(id, name, category, sub, icon, desc, objectives, xp, grade)| {
                json!({ "id": id, "name": name, "category": category, "subcategory": sub,
                    "icon": icon, "description": desc, "objectives": objectives, "xp": xp,
                    "grade": grade })
            },
        )
        .collect();
    Ok((
        [(header::CACHE_CONTROL, "public, max-age=3600")],
        Json(json!({ "achievements": list })),
    )
        .into_response())
}

const TIME: &str = r#"to_char(%s AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"')"#;

fn utc(col: &str) -> String {
    TIME.replace("%s", col)
}

/// `GET /api/rosters/{id}`: a roster's public page: its characters, when it was last updated,
/// and its current state (completed steps with dates, counters of steps in progress).
pub async fn roster(State(app): State<App>, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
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
        "SELECT name FROM roster_character WHERE roster_id = $1 GROUP BY name ORDER BY max(last_seen_at) DESC, name",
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
    let progress: Vec<(i32, i16, Vec<i32>)> = sqlx::query_as(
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

/// `GET /api/me/rosters`: the logged-in player's rosters.
pub async fn my_rosters(State(app): State<App>, account: Account) -> ApiResult<Json<Value>> {
    let rows: Vec<(i64, Vec<String>, i64, Option<String>)> = sqlx::query_as(&format!(
        "SELECT r.id,
                COALESCE((SELECT array_agg(DISTINCT c.name) FROM roster_character c WHERE c.roster_id = r.id), '{{}}'),
                (SELECT count(*) FROM roster_step s WHERE s.roster_id = r.id),
                (SELECT {} FROM upload u WHERE u.roster_id = r.id)
         FROM roster r WHERE r.account_id = $1 ORDER BY r.id",
        utc("max(u.received_at)")
    ))
    .bind(account.id)
    .fetch_all(&app.db)
    .await?;
    let list: Vec<Value> = rows
        .into_iter()
        .map(|(id, characters, steps, last_upload)| {
            json!({ "id": id, "characters": characters, "completed_steps": steps, "last_upload_at": last_upload })
        })
        .collect();
    Ok(Json(json!({ "rosters": list })))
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
