//! Logging in with Discord, and website sessions.
//!
//! Login is Discord's OAuth2 code flow with the `identify` scope only. A random `state`, kept in
//! a short-lived cookie, ties the callback to the browser that started the login. A session is
//! a random token in an HttpOnly cookie; the database keeps only its hash.

use axum::extract::{FromRequestParts, Query, State};
use axum::http::request::Parts;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use axum::Json;
use axum_extra::extract::cookie::{Cookie, CookieJar, SameSite};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::util::{hash_token, new_token, safe_next, ApiError, ApiResult, App};

pub const SESSION_COOKIE: &str = "ark_session";
const STATE_COOKIE: &str = "ark_oauth_state";
const NEXT_COOKIE: &str = "ark_oauth_next";
const SESSION_DAYS: i32 = 30;

fn cookie(app: &App, name: &'static str, value: String, max_age_secs: i64) -> Cookie<'static> {
    Cookie::build((name, value))
        .path("/")
        .http_only(true)
        .secure(app.cfg.secure_cookies())
        .same_site(SameSite::Lax)
        .max_age(time_secs(max_age_secs))
        .build()
}

fn time_secs(s: i64) -> time::Duration {
    time::Duration::seconds(s)
}

fn redirect_uri(app: &App) -> String {
    format!("{}/api/auth/discord/callback", app.cfg.public_url)
}

#[derive(Deserialize)]
pub struct LoginQuery {
    next: Option<String>,
}

/// `GET /api/auth/discord/login?next=/pair?code=…`: off to Discord.
pub async fn login(
    State(app): State<App>,
    jar: CookieJar,
    Query(q): Query<LoginQuery>,
) -> impl IntoResponse {
    let state = new_token("");
    let next = safe_next(q.next.as_deref());
    let url = reqwest::Url::parse_with_params(
        "https://discord.com/oauth2/authorize",
        &[
            ("response_type", "code"),
            ("client_id", app.cfg.discord_client_id.as_str()),
            ("scope", "identify"),
            ("state", state.as_str()),
            ("redirect_uri", redirect_uri(&app).as_str()),
            ("prompt", "none"),
        ],
    )
    .expect("static URL");
    let jar =
        jar.add(cookie(&app, STATE_COOKIE, state, 600))
            .add(cookie(&app, NEXT_COOKIE, next, 600));
    (jar, Redirect::to(url.as_str()))
}

#[derive(Deserialize)]
pub struct CallbackQuery {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
}

#[derive(Deserialize)]
struct DiscordUser {
    id: String,
    username: String,
    global_name: Option<String>,
    avatar: Option<String>,
}

/// `GET /api/auth/discord/callback`: Discord sends the browser back here.
pub async fn callback(
    State(app): State<App>,
    jar: CookieJar,
    Query(q): Query<CallbackQuery>,
) -> Response {
    let expected = jar.get(STATE_COOKIE).map(|c| c.value().to_string());
    let next = safe_next(jar.get(NEXT_COOKIE).map(|c| c.value()));
    let jar = jar
        .remove(Cookie::build(STATE_COOKIE).path("/"))
        .remove(Cookie::build(NEXT_COOKIE).path("/"));

    if q.error.is_some() {
        // The player pressed Cancel on Discord's page.
        return (jar, Redirect::to("/?login=cancelled")).into_response();
    }
    let (Some(code), Some(state), Some(expected)) = (q.code, q.state, expected) else {
        return (jar, Redirect::to("/?login=failed")).into_response();
    };
    if state != expected {
        return (jar, Redirect::to("/?login=failed")).into_response();
    }
    let user = match discord_user(&app, &code).await {
        Ok(u) => u,
        Err(e) => {
            tracing::warn!("discord login failed: {e}");
            return (jar, Redirect::to("/?login=failed")).into_response();
        }
    };
    match start_session(&app, &user).await {
        Ok(token) => {
            let jar = jar.add(cookie(
                &app,
                SESSION_COOKIE,
                token,
                i64::from(SESSION_DAYS) * 86_400,
            ));
            (jar, Redirect::to(&next)).into_response()
        }
        Err(e) => {
            tracing::error!("session: {e}");
            (jar, Redirect::to("/?login=failed")).into_response()
        }
    }
}

async fn discord_user(app: &App, code: &str) -> Result<DiscordUser, reqwest::Error> {
    let token: TokenResponse = app
        .http
        .post("https://discord.com/api/oauth2/token")
        .basic_auth(
            &app.cfg.discord_client_id,
            Some(&app.cfg.discord_client_secret),
        )
        .form(&[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", redirect_uri(app).as_str()),
        ])
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    app.http
        .get("https://discord.com/api/users/@me")
        .bearer_auth(token.access_token)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await
}

/// Creates or updates the account and returns a new session token.
async fn start_session(app: &App, user: &DiscordUser) -> Result<String, sqlx::Error> {
    let name = user.global_name.as_deref().unwrap_or(&user.username);
    let account_id: i64 = sqlx::query_scalar(
        "INSERT INTO account (discord_id, discord_name, avatar) VALUES ($1, $2, $3)
         ON CONFLICT (discord_id) DO UPDATE SET discord_name = EXCLUDED.discord_name, avatar = EXCLUDED.avatar
         RETURNING id",
    )
    .bind(&user.id)
    .bind(name)
    .bind(&user.avatar)
    .fetch_one(&app.db)
    .await?;
    let token = new_token("ars_");
    sqlx::query(
        "INSERT INTO session (token_hash, account_id, expires_at)
         VALUES ($1, $2, now() + make_interval(days => $3))",
    )
    .bind(hash_token(&token))
    .bind(account_id)
    .bind(SESSION_DAYS)
    .execute(&app.db)
    .await?;
    // Old sessions of anyone are cleaned up here rather than by a separate job.
    sqlx::query("DELETE FROM session WHERE expires_at < now()")
        .execute(&app.db)
        .await?;
    Ok(token)
}

/// The logged-in account; rejects with 401 when there is none.
pub struct Account {
    pub id: i64,
    pub discord_id: String,
    pub discord_name: String,
    pub avatar: Option<String>,
}

impl FromRequestParts<App> for Account {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self, Self::Rejection> {
        let jar = CookieJar::from_headers(&parts.headers);
        let Some(token) = jar.get(SESSION_COOKIE).map(|c| c.value().to_string()) else {
            return Err(ApiError(StatusCode::UNAUTHORIZED, "not logged in"));
        };
        let row: Option<(i64, String, String, Option<String>)> = sqlx::query_as(
            "SELECT a.id, a.discord_id, a.discord_name, a.avatar FROM session s
             JOIN account a ON a.id = s.account_id
             WHERE s.token_hash = $1 AND s.expires_at > now()",
        )
        .bind(hash_token(&token))
        .fetch_optional(&app.db)
        .await?;
        let (id, discord_id, discord_name, avatar) =
            row.ok_or(ApiError(StatusCode::UNAUTHORIZED, "not logged in"))?;
        Ok(Account {
            id,
            discord_id,
            discord_name,
            avatar,
        })
    }
}

/// `GET /api/me`
pub async fn me(account: Account) -> Json<Value> {
    let avatar = account.avatar.as_ref().map(|a| {
        format!(
            "https://cdn.discordapp.com/avatars/{}/{a}.png?size=64",
            account.discord_id
        )
    });
    Json(json!({ "name": account.discord_name, "avatar": avatar }))
}

/// `POST /api/auth/logout`
pub async fn logout(State(app): State<App>, jar: CookieJar) -> ApiResult<impl IntoResponse> {
    if let Some(c) = jar.get(SESSION_COOKIE) {
        sqlx::query("DELETE FROM session WHERE token_hash = $1")
            .bind(hash_token(c.value()))
            .execute(&app.db)
            .await?;
    }
    let jar = jar.remove(Cookie::build(SESSION_COOKIE).path("/"));
    Ok((jar, StatusCode::NO_CONTENT))
}
