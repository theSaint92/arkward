//! Arkward's web server.
//!
//! Configuration comes from the environment (or a `.env` file in the working directory):
//! `DATABASE_URL`, `DISCORD_CLIENT_ID`, `DISCORD_CLIENT_SECRET` (required), `ARKWARD_PUBLIC_URL`
//! (default `https://arkward.lol`) and `ARKWARD_LISTEN` (default `127.0.0.1:8740`; Apache proxies
//! to it), `ARKWARD_DATA_DIR` (default `data`, for raw upload files, icons and logs) and
//! `ARKWARD_WEB_DIR` (default `web/build`, the built website).
//!
//! `arkward-server import-codex [--force]` imports the achievement catalog instead of serving
//! (run hourly from cron; it needs only `DATABASE_URL` and `ARKWARD_DATA_DIR`).

mod auth;
mod board;
mod codex;
#[cfg(test)]
mod e2e;
mod pair;
mod site;
mod upload;
mod util;

use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::State;
use axum::http::{header, HeaderValue};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;
use tracing_subscriber::EnvFilter;

use util::{App, Config};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let _ = dotenvy::dotenv();
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    let url = std::env::var("DATABASE_URL").map_err(|_| "DATABASE_URL is not set")?;
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("import-codex") {
        let db = PgPoolOptions::new()
            .max_connections(2)
            .connect(&url)
            .await?;
        sqlx::migrate!().run(&db).await?;
        let data_dir = std::path::PathBuf::from(
            std::env::var("ARKWARD_DATA_DIR").unwrap_or_else(|_| "data".into()),
        );
        let force = args.iter().any(|a| a == "--force");
        let seed = args
            .iter()
            .position(|a| a == "--seed")
            .and_then(|i| args.get(i + 1))
            .map(std::path::PathBuf::from);
        return codex::run(&db, &data_dir, force, seed.as_deref())
            .await
            .map_err(Into::into);
    }
    let listen: SocketAddr = std::env::var("ARKWARD_LISTEN")
        .unwrap_or_else(|_| "127.0.0.1:8740".into())
        .parse()?;
    let cfg = Config::from_env()?;

    let db = PgPoolOptions::new()
        .max_connections(10)
        .connect(&url)
        .await?;
    sqlx::migrate!().run(&db).await?;
    tracing::info!("database ready, schema migrated");

    let http = reqwest::Client::builder()
        .user_agent(concat!("Arkward/", env!("CARGO_PKG_VERSION")))
        .timeout(std::time::Duration::from_secs(15))
        .build()?;
    let app = App {
        db,
        cfg: Arc::new(cfg),
        http,
    };

    let router = router(app);

    let listener = tokio::net::TcpListener::bind(listen).await?;
    tracing::info!("listening on http://{listen}");
    axum::serve(listener, router)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}

fn router(app: App) -> Router {
    // The website is one page app: any path that isn't a file (/roster/1, /account, /pair)
    // gets index.html, and the app shows the right page.
    let web = &app.cfg.web_dir;
    let site = tower_http::services::ServeDir::new(web)
        .fallback(tower_http::services::ServeFile::new(web.join("index.html")));
    Router::new()
        .route("/icons/achievements/{file}", get(achievement_icon))
        .route("/api/health", get(health))
        .route("/api/auth/discord/login", get(auth::login))
        .route("/api/auth/discord/callback", get(auth::callback))
        .route("/api/auth/logout", post(auth::logout))
        .route("/api/me", get(auth::me))
        .route("/api/pair/start", post(pair::start))
        .route("/api/pair/info", get(pair::info))
        .route("/api/pair/approve", post(pair::approve))
        .route("/api/pair/poll", post(pair::poll))
        .route("/api/devices", get(pair::devices))
        .route("/api/devices/{id}", delete(pair::remove_device))
        .route("/api/catalog", get(site::catalog))
        .route("/api/rosters/{key}", get(site::roster))
        .route("/api/leaderboard", get(board::leaderboard))
        .route("/api/me/rosters", get(site::my_rosters))
        .route("/api/me/rosters/{id}/settings", post(site::roster_settings))
        .route("/api/me/rosters/{id}/delete", post(site::delete_roster))
        .route(
            "/api/me/rosters/{id}/characters/remove",
            post(site::remove_character),
        )
        .route("/api/upload", post(upload::upload))
        .route("/api/device/unpair", post(upload::unpair))
        .route("/api/{*rest}", axum::routing::any(api_not_found))
        .fallback_service(site)
        .layer(axum::middleware::from_fn(web_cache))
        .layer(tower_http::compression::CompressionLayer::new())
        .layer(axum::extract::DefaultBodyLimit::max(4 * 1024 * 1024))
        .layer(axum::middleware::map_response(security_headers))
        .with_state(app)
}

/// Cache rules for the website's files: Vite's hashed bundles never change, everything else
/// (index.html above all) is checked on each visit so a new release shows up at once.
async fn web_cache(req: axum::extract::Request, next: axum::middleware::Next) -> Response {
    let immutable = req.uri().path().starts_with("/assets/");
    let mut res = next.run(req).await;
    if !res.headers().contains_key(header::CACHE_CONTROL) {
        let value = if immutable {
            "public, max-age=31536000, immutable"
        } else {
            "no-cache"
        };
        res.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static(value));
    }
    res
}

async fn api_not_found() -> axum::http::StatusCode {
    axum::http::StatusCode::NOT_FOUND
}

/// Headers on every response. `frame-ancestors 'none'` keeps the approval page out of other
/// sites' frames, so nobody can trick a player into clicking Approve.
async fn security_headers(mut res: Response) -> Response {
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'self'; script-src 'self'; style-src 'self'; \
             img-src 'self' https://cdn.discordapp.com; frame-ancestors 'none'; \
             base-uri 'none'; form-action 'self'",
        ),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("same-origin"),
    );
    h.insert(
        header::STRICT_TRANSPORT_SECURITY,
        HeaderValue::from_static("max-age=31536000"),
    );
    res
}

/// An achievement icon imported from lostarkcodex, from the data folder.
async fn achievement_icon(
    State(app): State<App>,
    axum::extract::Path(file): axum::extract::Path<String>,
) -> Response {
    let plain = file.ends_with(".webp")
        && file.len() < 100
        && file
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        && !file.starts_with('.');
    let path = app.cfg.data_dir.join("icons/achievements").join(&file);
    match plain.then(|| std::fs::read(path)) {
        Some(Ok(bytes)) => (
            [
                (header::CONTENT_TYPE, "image/webp"),
                (header::CACHE_CONTROL, "public, max-age=604800"),
            ],
            bytes,
        )
            .into_response(),
        _ => axum::http::StatusCode::NOT_FOUND.into_response(),
    }
}

/// Liveness plus a database round trip.
async fn health(State(app): State<App>) -> Json<Value> {
    let db = sqlx::query_scalar::<_, i32>("SELECT 1")
        .fetch_one(&app.db)
        .await
        .is_ok();
    Json(json!({ "ok": true, "db": db, "version": env!("CARGO_PKG_VERSION") }))
}
