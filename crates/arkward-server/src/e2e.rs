//! Upload end to end against a throwaway database, with real captures (not in the repo). Run with
//! `ARKWARD_TEST_ADMIN_URL=postgres://user:pw@host/postgres ARKWARD_TEST_CAPTURES=older.pcapng,newer.pcapng
//! cargo test -p arkward-server e2e -- --nocapture`. The test creates and drops its own database.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;
use sqlx::{Connection, PgConnection, PgPool};
use tower::ServiceExt;

use arkward_core::history::{apply, diff, Observed, RosterState};
use arkward_core::replay::replay_capture;
use arkward_core::session::LoginSnapshot;

use crate::util::{hash_token, App, Config};

const DB: &str = "arkward_e2e";

fn login(path: &str) -> LoginSnapshot {
    let bytes = std::fs::read(path).expect("read capture");
    replay_capture(&bytes, None)
        .expect("parse capture")
        .snapshots
        .pop()
        .expect("no login in capture")
}

async fn fresh_db(admin: &str) -> PgPool {
    let mut c = PgConnection::connect(admin)
        .await
        .expect("admin connection");
    sqlx::query(&format!("DROP DATABASE IF EXISTS {DB} WITH (FORCE)"))
        .execute(&mut c)
        .await
        .unwrap();
    sqlx::query(&format!("CREATE DATABASE {DB}"))
        .execute(&mut c)
        .await
        .unwrap();
    let url = format!("{}/{DB}", admin.rsplit_once('/').unwrap().0);
    let db = PgPoolOptions::new().connect(&url).await.unwrap();
    sqlx::migrate!().run(&db).await.unwrap();
    db
}

async fn post(app: &App, token: &str, body: Value) -> (StatusCode, Value) {
    let req = Request::post("/api/upload")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {token}"))
        .body(Body::from(body.to_string()))
        .unwrap();
    let res = crate::router(app.clone()).oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn get(app: &App, path: &str) -> (StatusCode, Value) {
    let req = Request::get(path).body(Body::empty()).unwrap();
    let res = crate::router(app.clone()).oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 24)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn body(snap: &LoginSnapshot, login_at_ms: i64) -> Value {
    json!({
        "app_version": "test",
        "build": "20261216_353",
        "login_at_ms": login_at_ms,
        "owner_key": snap.owner.expect("owner").to_string(),
        "character": { "region": "EUC", "name": "Tester" },
        "characters": ["Tester", "Second"],
        "payloads": snap.raw_payloads.iter().map(|p| STANDARD.encode(p)).collect::<Vec<_>>(),
    })
}

async fn count(db: &PgPool, sql: &str) -> i64 {
    sqlx::query_scalar(sql).fetch_one(db).await.unwrap()
}

#[tokio::test]
async fn e2e_upload_two_real_logins() {
    let (Ok(admin), Ok(paths)) = (
        std::env::var("ARKWARD_TEST_ADMIN_URL"),
        std::env::var("ARKWARD_TEST_CAPTURES"),
    ) else {
        eprintln!("skipped: ARKWARD_TEST_ADMIN_URL / ARKWARD_TEST_CAPTURES not set");
        return;
    };
    let (a, b) = paths.split_once(',').unwrap();
    let (older, newer) = (login(a), login(b));
    let db = fresh_db(&admin).await;
    let data = std::env::temp_dir().join(format!("arkward-e2e-{}", std::process::id()));
    let app = App {
        db: db.clone(),
        cfg: std::sync::Arc::new(Config {
            public_url: "http://test".into(),
            discord_client_id: String::new(),
            discord_client_secret: String::new(),
            data_dir: data.clone(),
            web_dir: data.clone(),
        }),
        http: reqwest::Client::new(),
    };

    let account: i64 = sqlx::query_scalar(
        "INSERT INTO account (discord_id, discord_name) VALUES ('1', 'tester') RETURNING id",
    )
    .fetch_one(&db)
    .await
    .unwrap();
    let token = "ard_test";
    sqlx::query("INSERT INTO device (account_id, name, token_hash) VALUES ($1, 'pc', $2)")
        .bind(account)
        .bind(hash_token(token))
        .execute(&db)
        .await
        .unwrap();

    // Not paired: refused.
    let (s, _) = post(&app, "ard_wrong", body(&older, 1_000)).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);

    // First login: diff #0, current state = the whole login.
    let (s, r) = post(&app, token, body(&older, 1_765_000_000_000)).await;
    eprintln!("first: {s} {r}");
    assert_eq!(r["outcome"], "new_diff");
    assert_eq!(r["seq"], 0);
    // The app is told a roster was registered, with whom.
    assert_eq!(r["roster"]["created"], true);
    assert_eq!(r["roster"]["main"], "Tester");
    assert_eq!(r["roster"]["added"], json!(["Tester", "Second"]));
    let want = Observed::from_snapshot(&older);
    assert_eq!(
        count(&db, "SELECT count(*) FROM roster_step").await,
        want.steps.len() as i64
    );

    // Same login again: unchanged, nothing new stored.
    // A shorter list (the game sends partial ones) adds a character and removes nobody; the
    // main stays the first of the longest list.
    let mut partial = body(&older, 1_765_000_100_000);
    partial["characters"] = json!(["Third"]);
    partial["character"] = json!({ "region": "EUC", "name": "Third" });
    let (_, r) = post(&app, token, partial).await;
    assert_eq!(r["outcome"], "unchanged");
    assert_eq!(r["roster"]["created"], false);
    assert_eq!(r["roster"]["main"], "Tester");
    assert_eq!(r["roster"]["added"], json!(["Third"]));
    let (_, r) = get(&app, "/api/rosters/Second").await;
    assert_eq!(r["characters"], json!(["Tester", "Third", "Second"]));
    assert_eq!(count(&db, "SELECT count(*) FROM upload").await, 1);

    // Second, newer login: diff #1 with only the changes.
    let (_, r) = post(&app, token, body(&newer, 1_766_000_000_000)).await;
    eprintln!("second: {r}");
    assert_eq!(r["outcome"], "new_diff");
    assert_eq!(r["seq"], 1);
    let ops = r["ops"].as_i64().unwrap();
    assert_eq!(count(&db, "SELECT count(*) FROM diff_op").await, ops);

    // The stored current state is exactly the newer login and matches the head hash.
    let mut tx = db.begin().await.unwrap();
    let state = crate::upload::load_state(&mut tx, 1).await.ok().unwrap();
    tx.rollback().await.unwrap();
    // Same chain in memory (a step whose date only jittered keeps its first date).
    let mut expected = RosterState::default();
    let first = diff(&expected, &Observed::from_snapshot(&older));
    apply(&mut expected, &first).unwrap();
    let second = diff(&expected, &Observed::from_snapshot(&newer));
    apply(&mut expected, &second).unwrap();
    assert!(state == expected, "current state equals the newer login");
    let head: Vec<u8> = sqlx::query_scalar("SELECT head_hash FROM roster")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(head, expected.hash().to_vec());

    // The older login arriving afterwards is late: kept aside, not diffed.
    let (_, r) = post(&app, token, body(&older, 1_765_500_000_000)).await;
    assert_eq!(r["outcome"], "late");
    assert_eq!(count(&db, "SELECT count(*) FROM diff").await, 2);

    // The roster page opens by number and by any of its characters' names, in any case.
    let id: i64 = sqlx::query_scalar("SELECT id FROM roster")
        .fetch_one(&db)
        .await
        .unwrap();
    for key in [id.to_string(), "Tester".into(), "second".into()] {
        let (s, r) = get(&app, &format!("/api/rosters/{key}")).await;
        assert_eq!((s, r["id"].as_i64()), (StatusCode::OK, Some(id)), "{key}");
    }
    let (s, _) = get(&app, "/api/rosters/Nobody").await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    // A different account can't upload to this roster.
    let other: i64 = sqlx::query_scalar(
        "INSERT INTO account (discord_id, discord_name) VALUES ('2', 'other') RETURNING id",
    )
    .fetch_one(&db)
    .await
    .unwrap();
    sqlx::query("INSERT INTO device (account_id, name, token_hash) VALUES ($1, 'pc2', $2)")
        .bind(other)
        .bind(hash_token("ard_other"))
        .execute(&db)
        .await
        .unwrap();
    let (s, _) = post(&app, "ard_other", body(&newer, 1_767_000_000_000)).await;
    assert_eq!(s, StatusCode::CONFLICT);

    // Garbage: undecodable, raw kept with no expiry.
    let mut junk = body(&newer, 1_767_000_000_000);
    junk["payloads"] = json!([STANDARD.encode([0u8; 64])]);
    let (_, r) = post(&app, token, junk).await;
    assert_eq!(r["outcome"], "undecodable");
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM raw_file WHERE keep_until IS NULL"
        )
        .await,
        1
    );
    assert_eq!(count(&db, "SELECT count(*) FROM raw_file").await, 4);

    // Deleting the account removes everything of it.
    sqlx::query("DELETE FROM account WHERE id = $1")
        .bind(account)
        .execute(&db)
        .await
        .unwrap();
    for t in [
        "roster",
        "upload",
        "diff",
        "diff_op",
        "roster_step",
        "roster_progress",
        "raw_file",
    ] {
        assert_eq!(
            count(&db, &format!("SELECT count(*) FROM {t}")).await,
            0,
            "{t}"
        );
    }

    db.close().await;
    let _ = std::fs::remove_dir_all(data);
    let mut c = PgConnection::connect(&admin).await.unwrap();
    sqlx::query(&format!("DROP DATABASE {DB} WITH (FORCE)"))
        .execute(&mut c)
        .await
        .unwrap();
}
