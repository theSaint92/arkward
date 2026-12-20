//! Pairing a PC running the app with an account, and listing or removing paired PCs.
//!
//! 1. The app calls `start` and gets a long `secret` (kept) and a short `code` (shown).
//! 2. It opens `/pair?code=…`; the logged-in player compares the code and approves it.
//! 3. The app calls `poll` with its secret until it gets its device token.
//!
//! The code alone can't fetch the token, and the player approves only a code their own app shows.

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::auth::Account;
use crate::util::{
    hash_token, new_token, new_user_code, normalise_user_code, ApiError, ApiResult, App,
};

const PAIRING_MINUTES: i32 = 10;
/// Seconds the app should wait between polls.
const POLL_INTERVAL: u32 = 2;

#[derive(Deserialize)]
pub struct StartBody {
    /// Shown to the player on the approval page and in their device list, e.g. the PC's name.
    device_name: String,
}

/// `POST /api/pair/start` (called by the app, no login).
pub async fn start(State(app): State<App>, Json(body): Json<StartBody>) -> ApiResult<Json<Value>> {
    let name: String = body.device_name.trim().chars().take(64).collect();
    let name = if name.is_empty() {
        "Windows PC".to_string()
    } else {
        name
    };
    let secret = new_token("arp_");
    // A clash of codes is unlikely but possible: try again with a new one.
    for _ in 0..5 {
        let code = new_user_code();
        let inserted = sqlx::query(
            "INSERT INTO pairing (user_code, secret_hash, device_name, expires_at)
             VALUES ($1, $2, $3, now() + make_interval(mins => $4))
             ON CONFLICT (user_code) DO NOTHING",
        )
        .bind(&code)
        .bind(hash_token(&secret))
        .bind(&name)
        .bind(PAIRING_MINUTES)
        .execute(&app.db)
        .await?
        .rows_affected();
        if inserted == 1 {
            sqlx::query("DELETE FROM pairing WHERE expires_at < now()")
                .execute(&app.db)
                .await?;
            return Ok(Json(json!({
                "code": code,
                "secret": secret,
                "verify_url": format!("{}/pair?code={code}", app.cfg.public_url),
                "expires_in": PAIRING_MINUTES * 60,
                "interval": POLL_INTERVAL,
            })));
        }
    }
    Err(ApiError(StatusCode::SERVICE_UNAVAILABLE, "try again"))
}

#[derive(Deserialize)]
pub struct CodeQuery {
    code: String,
}

/// `GET /api/pair/info?code=…` (approval page): what is asking to be paired.
pub async fn info(
    State(app): State<App>,
    _account: Account,
    Query(q): Query<CodeQuery>,
) -> ApiResult<Json<Value>> {
    let code =
        normalise_user_code(&q.code).ok_or(ApiError(StatusCode::NOT_FOUND, "unknown code"))?;
    let row: Option<(String, bool)> = sqlx::query_as(
        "SELECT device_name, approved_by IS NOT NULL FROM pairing
         WHERE user_code = $1 AND expires_at > now()",
    )
    .bind(&code)
    .fetch_optional(&app.db)
    .await?;
    let (device_name, approved) =
        row.ok_or(ApiError(StatusCode::NOT_FOUND, "unknown or expired code"))?;
    Ok(Json(
        json!({ "code": code, "device_name": device_name, "approved": approved }),
    ))
}

#[derive(Deserialize)]
pub struct ApproveBody {
    code: String,
}

/// `POST /api/pair/approve` (approval page, logged in).
pub async fn approve(
    State(app): State<App>,
    account: Account,
    Json(body): Json<ApproveBody>,
) -> ApiResult<StatusCode> {
    let code =
        normalise_user_code(&body.code).ok_or(ApiError(StatusCode::NOT_FOUND, "unknown code"))?;
    let done = sqlx::query(
        "UPDATE pairing SET approved_by = $1
         WHERE user_code = $2 AND expires_at > now() AND approved_by IS NULL",
    )
    .bind(account.id)
    .bind(&code)
    .execute(&app.db)
    .await?
    .rows_affected();
    if done == 1 {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError(
            StatusCode::NOT_FOUND,
            "unknown, expired or already approved code",
        ))
    }
}

#[derive(Deserialize)]
pub struct PollBody {
    secret: String,
}

/// `POST /api/pair/poll` (called by the app): pending, approved (with the device token) or gone.
pub async fn poll(
    State(app): State<App>,
    Json(body): Json<PollBody>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let mut tx = app.db.begin().await?;
    let row: Option<(i64, String, Option<i64>, bool)> = sqlx::query_as(
        "SELECT id, device_name, approved_by, expires_at > now() FROM pairing
         WHERE secret_hash = $1 FOR UPDATE",
    )
    .bind(hash_token(&body.secret))
    .fetch_optional(&mut *tx)
    .await?;
    let Some((pairing_id, device_name, approved_by, live)) = row else {
        return Ok((StatusCode::GONE, Json(json!({ "status": "expired" }))));
    };
    let Some(account_id) = approved_by else {
        return Ok(if live {
            (StatusCode::ACCEPTED, Json(json!({ "status": "pending" })))
        } else {
            (StatusCode::GONE, Json(json!({ "status": "expired" })))
        });
    };
    let token = new_token("ard_");
    sqlx::query("INSERT INTO device (account_id, name, token_hash) VALUES ($1, $2, $3)")
        .bind(account_id)
        .bind(&device_name)
        .bind(hash_token(&token))
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM pairing WHERE id = $1")
        .bind(pairing_id)
        .execute(&mut *tx)
        .await?;
    let name: String = sqlx::query_scalar("SELECT discord_name FROM account WHERE id = $1")
        .bind(account_id)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok((
        StatusCode::OK,
        Json(json!({ "status": "approved", "device_token": token, "account": { "name": name } })),
    ))
}

/// `GET /api/devices` (logged in).
pub async fn devices(State(app): State<App>, account: Account) -> ApiResult<Json<Value>> {
    let rows: Vec<(i64, String, String, Option<String>)> = sqlx::query_as(
        "SELECT id, name, to_char(paired_at, 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"'),
                to_char(last_seen_at, 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"')
         FROM device WHERE account_id = $1 ORDER BY paired_at",
    )
    .bind(account.id)
    .fetch_all(&app.db)
    .await?;
    let list: Vec<Value> = rows
        .into_iter()
        .map(|(id, name, paired_at, last_seen_at)| {
            json!({ "id": id, "name": name, "paired_at": paired_at, "last_seen_at": last_seen_at })
        })
        .collect();
    Ok(Json(json!({ "devices": list })))
}

/// `DELETE /api/devices/{id}` (logged in): the device's token stops working at once.
pub async fn remove_device(
    State(app): State<App>,
    account: Account,
    Path(id): Path<i64>,
) -> ApiResult<StatusCode> {
    let done = sqlx::query("DELETE FROM device WHERE id = $1 AND account_id = $2")
        .bind(id)
        .bind(account.id)
        .execute(&app.db)
        .await?
        .rows_affected();
    if done == 1 {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError(StatusCode::NOT_FOUND, "no such device"))
    }
}
