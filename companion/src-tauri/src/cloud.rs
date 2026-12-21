//! Talking to arkward.lol: pairing this PC with an account, asking before a roster is uploaded,
//! and uploading logins of connected rosters.
//!
//! Nothing leaves the PC for a roster until the player connects it. Until then only that
//! roster's newest login is kept, in the app's data folder, so it can be sent once they say yes.
//! The device token lives in Windows Credential Manager, never in a file.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use arkward_core::session::LoginSnapshot;
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tauri::{AppHandle, Manager};

use crate::log;

fn base_url() -> String {
    // A development build may point at a local server; the shipped app always uses arkward.lol.
    #[cfg(debug_assertions)]
    if let Ok(u) = std::env::var("ARKWARD_URL") {
        return u.trim_end_matches('/').to_string();
    }
    "https://arkward.lol".to_string()
}

const KEYRING_SERVICE: &str = "arkward.lol";
const KEYRING_USER: &str = "device-token";
/// How often held uploads that failed (no network, server down) are tried again.
const RETRY_EVERY: Duration = Duration::from_secs(10 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Choice {
    Connected,
    Declined,
}

/// What the app remembers about one roster (`rosters.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Roster {
    choice: Option<Choice>,
    completed_steps: usize,
    /// The character seen logging in most recently, when the app could read it.
    #[serde(default)]
    character: Option<String>,
    first_seen_ms: u64,
    last_upload_ms: Option<u64>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Saved {
    /// The account name the device was paired with, for display.
    account: Option<String>,
    /// Key: the roster's owner number, as text.
    rosters: BTreeMap<String, Roster>,
}

/// The newest login of a roster, waiting to be uploaded (`held/<owner>.json`).
#[derive(Serialize, Deserialize)]
struct Held {
    login_at_ms: u64,
    #[serde(default)]
    character: Option<String>,
    payloads: Vec<String>,
}

/// What the window shows. Owner numbers are only used as keys between window and app.
#[derive(Debug, Clone, Default, Serialize)]
pub struct View {
    pub paired: bool,
    pub account: Option<String>,
    /// The code to compare on the website while pairing.
    pub pairing_code: Option<String>,
    /// The first roster still waiting for a yes or no.
    pub ask: Option<RosterView>,
    pub rosters: Vec<RosterView>,
    /// The last thing that went wrong, in words, until something works again.
    pub problem: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RosterView {
    pub key: String,
    pub completed_steps: usize,
    pub character: Option<String>,
    pub choice: Option<Choice>,
    pub last_upload_ms: Option<u64>,
    /// A login is held for it (waiting for consent, or for the network).
    pub waiting: bool,
}

pub struct Cloud {
    dir: PathBuf,
    saved: Mutex<Saved>,
    pairing_code: Mutex<Option<String>>,
    problem: Mutex<Option<String>>,
    flushing: AtomicBool,
    http: reqwest::Client,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn token() -> Option<String> {
    keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER)
        .ok()?
        .get_password()
        .ok()
}

fn set_token(t: Option<&str>) -> Result<(), String> {
    let e = keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER).map_err(|e| e.to_string())?;
    match t {
        Some(t) => e.set_password(t).map_err(|e| e.to_string()),
        None => match e.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.to_string()),
        },
    }
}

impl Cloud {
    pub fn new(dir: PathBuf) -> Self {
        let saved = std::fs::read(dir.join("rosters.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let http = reqwest::Client::builder()
            .user_agent(concat!("ArkwardCompanion/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(30))
            .build()
            .expect("HTTP client");
        Cloud {
            dir,
            saved: Mutex::new(saved),
            pairing_code: Mutex::new(None),
            problem: Mutex::new(None),
            flushing: AtomicBool::new(false),
            http,
        }
    }

    fn save(&self, saved: &Saved) {
        let _ = std::fs::create_dir_all(&self.dir);
        let tmp = self.dir.join("rosters.json.tmp");
        if std::fs::write(&tmp, serde_json::to_vec_pretty(saved).expect("serializes")).is_ok() {
            let _ = std::fs::rename(&tmp, self.dir.join("rosters.json"));
        }
    }

    fn held_path(&self, key: &str) -> PathBuf {
        self.dir.join("held").join(format!("{key}.json"))
    }

    fn has_held(&self, key: &str) -> bool {
        self.held_path(key).exists()
    }

    fn drop_held(&self, key: &str) {
        let _ = std::fs::remove_file(self.held_path(key));
    }

    fn set_problem(&self, p: Option<String>) {
        if let Some(p) = &p {
            log::line(&format!("arkward.lol: {p}"));
        }
        *self.problem.lock().unwrap() = p;
    }

    pub fn view(&self) -> View {
        let saved = self.saved.lock().unwrap();
        let rosters: Vec<RosterView> = saved
            .rosters
            .iter()
            .map(|(k, r)| RosterView {
                key: k.clone(),
                completed_steps: r.completed_steps,
                character: r.character.clone(),
                choice: r.choice,
                last_upload_ms: r.last_upload_ms,
                waiting: self.has_held(k),
            })
            .collect();
        let paired = token().is_some();
        View {
            paired,
            account: saved.account.clone(),
            pairing_code: self.pairing_code.lock().unwrap().clone(),
            ask: paired
                .then(|| {
                    rosters
                        .iter()
                        .find(|r| r.choice.is_none() && r.waiting)
                        .cloned()
                })
                .flatten(),
            rosters,
            problem: self.problem.lock().unwrap().clone(),
        }
    }
}

fn cloud(app: &AppHandle) -> tauri::State<'_, Cloud> {
    app.state::<Cloud>()
}

/// A login was read. Keeps it if its roster may be uploaded later, then uploads what it can.
pub fn login(app: &AppHandle, snap: &LoginSnapshot) {
    let Some(owner) = snap.owner else {
        log::line("login without a progress message: roster unknown, not kept");
        return;
    };
    let key = owner.to_string();
    let c = cloud(app);
    {
        let mut saved = c.saved.lock().unwrap();
        let r = saved.rosters.entry(key.clone()).or_insert(Roster {
            choice: None,
            completed_steps: 0,
            character: None,
            first_seen_ms: now_ms(),
            last_upload_ms: None,
        });
        r.completed_steps = snap.completed.len();
        if snap.character.is_some() {
            r.character = snap.character.clone();
        }
        let choice = r.choice;
        c.save(&saved);
        if choice == Some(Choice::Declined) {
            return;
        }
    }
    let held = Held {
        login_at_ms: now_ms(),
        character: snap.character.clone(),
        payloads: snap
            .raw_payloads
            .iter()
            .map(|p| STANDARD.encode(p))
            .collect(),
    };
    let path = c.held_path(&key);
    let _ = std::fs::create_dir_all(path.parent().expect("has parent"));
    // Only the newest login of a roster is kept: this replaces any older one.
    if let Err(e) = std::fs::write(&path, serde_json::to_vec(&held).expect("serializes")) {
        log::line(&format!("couldn't keep the login: {e}"));
    }
    flush(app);
}

/// Uploads every held login of a connected roster, in the background. One run at a time.
pub fn flush(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let c = cloud(&app);
        if c.flushing.swap(true, Ordering::SeqCst) {
            return;
        }
        let result = flush_now(&app).await;
        c.flushing.store(false, Ordering::SeqCst);
        if let Err(p) = result {
            c.set_problem(Some(p));
        }
        crate::emit_status(&app);
    });
}

async fn flush_now(app: &AppHandle) -> Result<(), String> {
    let c = cloud(app);
    let Some(token) = token() else { return Ok(()) };
    let ready: Vec<String> = {
        let saved = c.saved.lock().unwrap();
        saved
            .rosters
            .iter()
            .filter(|(k, r)| r.choice == Some(Choice::Connected) && c.has_held(k))
            .map(|(k, _)| k.clone())
            .collect()
    };
    for key in ready {
        let Ok(bytes) = std::fs::read(c.held_path(&key)) else {
            continue;
        };
        let Ok(held) = serde_json::from_slice::<Held>(&bytes) else {
            c.drop_held(&key);
            continue;
        };
        let res = c
            .http
            .post(format!("{}/api/upload", base_url()))
            .bearer_auth(&token)
            .json(&json!({
                "app_version": env!("CARGO_PKG_VERSION"),
                "build": null,
                "login_at_ms": held.login_at_ms,
                "owner_key": key,
                "character": held.character.as_ref().map(|n| json!({ "name": n })),
                "payloads": held.payloads,
            }))
            .send()
            .await
            .map_err(|e| format!("can't reach arkward.lol ({e}); trying again later"))?;
        let status = res.status();
        let body: serde_json::Value = res.json().await.unwrap_or_default();
        match status.as_u16() {
            200 => {
                log::line(&format!("uploaded: {body}"));
                c.drop_held(&key);
                let mut saved = c.saved.lock().unwrap();
                if let Some(r) = saved.rosters.get_mut(&key) {
                    r.last_upload_ms = Some(now_ms());
                }
                c.save(&saved);
                c.set_problem(None);
            }
            401 => {
                // The PC was removed on the website.
                let _ = set_token(None);
                c.saved.lock().unwrap().account = None;
                return Err(
                    "this PC was disconnected on arkward.lol. Connect it again to upload.".into(),
                );
            }
            409 => {
                c.drop_held(&key);
                return Err(
                    "a roster you play is connected to another arkward.lol account.".into(),
                );
            }
            422 => {
                // The server refuses this login as it is; sending it again won't help.
                c.drop_held(&key);
                log::line(&format!("upload refused: {body}"));
            }
            _ => {
                return Err(format!("arkward.lol answered {status}; trying again later"));
            }
        }
    }
    Ok(())
}

/// Retries held uploads now and then (after a network problem, or the server being down).
pub fn spawn_retry(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        loop {
            flush(&app);
            tokio::time::sleep(RETRY_EVERY).await;
        }
    });
}

#[derive(Deserialize)]
struct PairStart {
    code: String,
    secret: String,
    verify_url: String,
    expires_in: u64,
    interval: u64,
}

/// "Connect to arkward.lol": opens the approval page and waits for the player to approve.
pub fn pair(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let c = cloud(&app);
        if c.pairing_code.lock().unwrap().is_some() {
            return;
        }
        let device_name = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Windows PC".into());
        let start = async {
            c.http
                .post(format!("{}/api/pair/start", base_url()))
                .json(&json!({ "device_name": device_name }))
                .send()
                .await?
                .error_for_status()?
                .json::<PairStart>()
                .await
        };
        let p = match start.await {
            Ok(p) => p,
            Err(e) => {
                c.set_problem(Some(format!("can't reach arkward.lol ({e})")));
                crate::emit_status(&app);
                return;
            }
        };
        *c.pairing_code.lock().unwrap() = Some(p.code.clone());
        c.set_problem(None);
        crate::emit_status(&app);
        crate::open_url(&p.verify_url);

        let deadline = std::time::Instant::now() + Duration::from_secs(p.expires_in);
        let outcome = loop {
            tokio::time::sleep(Duration::from_secs(p.interval.max(1))).await;
            if c.pairing_code.lock().unwrap().is_none() {
                break Err(None); // cancelled in the window
            }
            if std::time::Instant::now() > deadline {
                break Err(Some(
                    "the code expired. Click Connect to get a new one.".to_string(),
                ));
            }
            let Ok(res) = c
                .http
                .post(format!("{}/api/pair/poll", base_url()))
                .json(&json!({ "secret": p.secret }))
                .send()
                .await
            else {
                continue; // a network blip: keep waiting
            };
            match res.status().as_u16() {
                202 => continue,
                200 => {
                    let body: serde_json::Value = res.json().await.unwrap_or_default();
                    match body["device_token"].as_str() {
                        Some(t) => {
                            break Ok((
                                t.to_string(),
                                body["account"]["name"].as_str().map(String::from),
                            ))
                        }
                        None => break Err(Some("unexpected answer from arkward.lol".into())),
                    }
                }
                _ => {
                    break Err(Some(
                        "the code expired. Click Connect to get a new one.".into(),
                    ))
                }
            }
        };
        *c.pairing_code.lock().unwrap() = None;
        match outcome {
            Ok((t, account)) => match set_token(Some(&t)) {
                Ok(()) => {
                    log::line("paired with arkward.lol");
                    let mut saved = c.saved.lock().unwrap();
                    saved.account = account;
                    c.save(&saved);
                }
                Err(e) => c.set_problem(Some(format!("couldn't save the connection: {e}"))),
            },
            Err(p) => c.set_problem(p),
        }
        crate::emit_status(&app);
        flush(&app);
    });
}

pub fn cancel_pairing(app: &AppHandle) {
    *cloud(app).pairing_code.lock().unwrap() = None;
}

/// Forgets the pairing here and on arkward.lol. Rosters' choices are kept for a next pairing.
pub fn unpair(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let c = cloud(&app);
        if let Some(t) = token() {
            let _ = c
                .http
                .post(format!("{}/api/device/unpair", base_url()))
                .bearer_auth(t)
                .send()
                .await;
        }
        if let Err(e) = set_token(None) {
            c.set_problem(Some(format!("couldn't remove the connection: {e}")));
        }
        c.saved.lock().unwrap().account = None;
        let saved = c.saved.lock().unwrap();
        c.save(&saved);
        drop(saved);
        log::line("unpaired");
        crate::emit_status(&app);
    });
}

/// The player's answer for a roster: connect (upload from now on), decline, or disconnect and
/// delete its data on arkward.lol.
pub fn decide(app: &AppHandle, key: &str, action: &str) {
    let c = cloud(app);
    {
        let mut saved = c.saved.lock().unwrap();
        let Some(r) = saved.rosters.get_mut(key) else {
            return;
        };
        r.choice = Some(match action {
            "connect" => Choice::Connected,
            "decline" | "disconnect" | "delete" => Choice::Declined,
            _ => return,
        });
        c.save(&saved);
    }
    log::line(&format!("roster {action}"));
    match action {
        "connect" => flush(app),
        "delete" => {
            c.drop_held(key);
            let app = app.clone();
            let key = key.to_string();
            tauri::async_runtime::spawn(async move {
                let c = cloud(&app);
                let Some(t) = token() else { return };
                let res = c
                    .http
                    .post(format!("{}/api/roster/delete", base_url()))
                    .bearer_auth(t)
                    .json(&json!({ "owner_key": key }))
                    .send()
                    .await;
                match res {
                    Ok(r) if r.status().is_success() => {
                        log::line("roster deleted on arkward.lol");
                        let mut saved = c.saved.lock().unwrap();
                        if let Some(r) = saved.rosters.get_mut(&key) {
                            r.last_upload_ms = None;
                        }
                        c.save(&saved);
                    }
                    _ => c.set_problem(Some(
                        "couldn't delete the roster on arkward.lol. Try again, or remove it on the website."
                            .into(),
                    )),
                }
                crate::emit_status(&app);
            });
        }
        _ => c.drop_held(key),
    }
}
