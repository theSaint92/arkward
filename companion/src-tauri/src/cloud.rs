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
    /// The roster's number on arkward.lol and its main character, from the last upload's answer.
    #[serde(default)]
    site_id: Option<i64>,
    #[serde(default)]
    main: Option<String>,
    /// What the last upload changed, in words ("Registered as a new roster…"), when it did.
    #[serde(default)]
    note: Option<String>,
    /// Every character seen on this roster (logging in, or on its character list). They tell the
    /// rosters of one game account apart: the owner number is the same on every server.
    #[serde(default)]
    characters: Vec<String>,
}

impl Roster {
    fn new() -> Self {
        Roster {
            choice: None,
            completed_steps: 0,
            character: None,
            first_seen_ms: now_ms(),
            last_upload_ms: None,
            site_id: None,
            main: None,
            note: None,
            characters: Vec::new(),
        }
    }

    fn has(&self, name: &str) -> bool {
        self.characters.iter().any(|c| c.eq_ignore_ascii_case(name))
    }

    fn learn(&mut self, name: &str) {
        if !name.is_empty() && !self.has(name) {
            self.characters.push(name.to_string());
        }
    }
}

/// The game account's owner number in a roster key: `<owner>` for its first roster,
/// `<owner>-<n>` for others.
fn owner_of(key: &str) -> &str {
    key.split('-').next().unwrap_or(key)
}

/// Which of the saved rosters a login belongs to, if any: the one with its character, else the
/// one sharing names with its character list. With no names to go by, the one with most
/// completed steps that the login still has (steps never get uncompleted), and a roster from
/// before rosters had characters is claimed by the first login that comes. The server checks the
/// same way, by the achievements themselves.
fn roster_key_for(
    rosters: &BTreeMap<String, Roster>,
    owner: &str,
    snap: &LoginSnapshot,
) -> Option<String> {
    let mine: Vec<(&String, &Roster)> = rosters
        .iter()
        .filter(|(k, _)| owner_of(k) == owner)
        .collect();
    if let Some(c) = &snap.character {
        if let Some((k, _)) = mine.iter().find(|(_, r)| r.has(c)) {
            return Some((*k).clone());
        }
    }
    if let Some((k, _)) = mine
        .iter()
        .find(|(_, r)| snap.roster_characters.iter().any(|n| r.has(n)))
    {
        return Some((*k).clone());
    }
    if let Some((k, _)) = mine.iter().find(|(_, r)| r.characters.is_empty()) {
        return Some((*k).clone());
    }
    if snap.roster_characters.is_empty() {
        // No character list (a character swap sends none): go by achievements. A roster's
        // completed steps only grow, so its login has at least as many. A character it doesn't
        // know yet (made since its last list) only joins a roster about its size: a new roster's
        // first login is far smaller than any other roster of the account.
        let n = snap.completed.len();
        let close = snap.character.is_some();
        return mine
            .iter()
            .filter(|(_, r)| r.completed_steps <= n && (!close || r.completed_steps * 10 >= n * 9))
            .max_by_key(|(_, r)| r.completed_steps)
            .map(|(k, _)| (*k).clone());
    }
    None
}

/// A key for a new roster of this owner.
fn new_roster_key(rosters: &BTreeMap<String, Roster>, owner: &str) -> String {
    if !rosters.contains_key(owner) {
        return owner.to_string();
    }
    (2..)
        .map(|n| format!("{owner}-{n}"))
        .find(|k| !rosters.contains_key(k))
        .expect("a free key")
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Saved {
    /// The account name the device was paired with, for display.
    account: Option<String>,
    /// Key: the roster's owner number, as text.
    rosters: BTreeMap<String, Roster>,
    /// "Start with Windows" was set up on the first run (after that, it's the player's choice).
    #[serde(default)]
    autostart_set: bool,
}

/// What arkward.lol answered about the roster an upload went to.
struct Told {
    id: i64,
    created: bool,
    main: Option<String>,
    added: Vec<String>,
}

impl Told {
    fn read(v: &serde_json::Value) -> Option<Told> {
        Some(Told {
            id: v["id"].as_i64()?,
            created: v["created"].as_bool().unwrap_or(false),
            main: v["main"].as_str().map(String::from),
            added: v["added"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|n| n.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default(),
        })
    }

    /// A title and a sentence for the player, when the upload changed something they should know.
    fn message(&self) -> Option<(String, String)> {
        let whose = self
            .main
            .as_deref()
            .map_or("The roster".to_string(), |m| format!("{m}'s roster"));
        let names = |list: &[String]| match list {
            [one] => one.clone(),
            [rest @ .., last] if rest.len() < 4 => format!("{} and {last}", rest.join(", ")),
            _ => format!("{} characters", list.len()),
        };
        if self.created {
            let with = match self.added.as_slice() {
                [] => String::new(),
                list => format!(" with {}", names(list)),
            };
            Some((
                "New roster on arkward.lol".into(),
                format!("{whose} was registered as a new roster{with}."),
            ))
        } else if !self.added.is_empty() {
            let verb = if self.added.len() == 1 { "was" } else { "were" };
            Some((
                "Roster updated on arkward.lol".into(),
                format!("{} {verb} added to {whose}.", names(&self.added)),
            ))
        } else {
            None
        }
    }
}

/// Where a roster's page is on arkward.lol: by its main character, else by its number.
pub fn roster_url(app: &AppHandle, key: &str) -> Option<String> {
    let c = cloud(app);
    let saved = c.saved.lock().unwrap();
    let r = saved.rosters.get(key)?;
    let id = r.site_id?;
    let path = r.main.as_deref().map_or(id.to_string(), encode_path);
    Some(format!("{}/roster/{path}", base_url()))
}

/// Percent-encodes a character name for a URL path (names may hold non-ASCII letters).
fn encode_path(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Sets "Start with Windows" on once, at the first run; later runs leave the player's choice.
pub fn first_run_autostart(app: &AppHandle) {
    let c = cloud(app);
    let mut saved = c.saved.lock().unwrap();
    if !saved.autostart_set {
        crate::set_autostart(app, true);
        saved.autostart_set = true;
        c.save(&saved);
    }
}

/// The newest login of a roster, waiting to be uploaded (`held/<owner>.json`).
#[derive(Serialize, Deserialize)]
struct Held {
    login_at_ms: u64,
    #[serde(default)]
    character: Option<String>,
    /// The roster's characters from the character-select screen.
    #[serde(default)]
    characters: Vec<String>,
    payloads: Vec<String>,
    /// The messages the names came from, sent along for working out roster identity.
    #[serde(default)]
    context: Vec<String>,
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
    /// The roster's main character on arkward.lol, once an upload told us.
    pub main: Option<String>,
    /// What the last upload changed on arkward.lol, in words.
    pub note: Option<String>,
    /// arkward.lol knows this roster, so its page can be opened.
    pub on_site: bool,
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
                main: r.main.clone(),
                note: r.note.clone(),
                on_site: r.site_id.is_some(),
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
    let owner = owner.to_string();
    let c = cloud(app);
    let key = {
        let mut saved = c.saved.lock().unwrap();
        let key = roster_key_for(&saved.rosters, &owner, snap)
            .unwrap_or_else(|| new_roster_key(&saved.rosters, &owner));
        let r = saved.rosters.entry(key.clone()).or_insert_with(Roster::new);
        r.completed_steps = snap.completed.len();
        if let Some(name) = &snap.character {
            r.character = Some(name.clone());
            r.learn(name);
        }
        for name in &snap.roster_characters {
            r.learn(name);
        }
        let choice = r.choice;
        c.save(&saved);
        if choice == Some(Choice::Declined) {
            return;
        }
        key
    };
    let held = Held {
        login_at_ms: now_ms(),
        character: snap.character.clone(),
        characters: snap.roster_characters.clone(),
        payloads: snap
            .raw_payloads
            .iter()
            .map(|p| STANDARD.encode(p))
            .collect(),
        context: snap
            .context_payloads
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
                "owner_key": owner_of(&key),
                "character": held.character.as_ref().map(|n| json!({ "name": n })),
                "characters": held.characters,
                "payloads": held.payloads,
                "context": held.context,
            }))
            .send()
            .await
            .map_err(|e| format!("can't reach arkward.lol ({e}); trying again later"))?;
        let status = res.status();
        let body: serde_json::Value = res.json().await.unwrap_or_default();
        match status.as_u16() {
            200 => {
                log::line(&format!("uploaded: {}", body["outcome"]));
                c.drop_held(&key);
                let told = Told::read(&body["roster"]);
                let mut saved = c.saved.lock().unwrap();
                if let Some(r) = saved.rosters.get_mut(&key) {
                    r.last_upload_ms = Some(now_ms());
                    if let Some(t) = &told {
                        r.site_id = Some(t.id);
                        r.main = t.main.clone().or(r.main.take());
                        if let Some((title, text)) = t.message() {
                            log::line(&format!("arkward.lol: {text}"));
                            r.note = Some(text.clone());
                            crate::notify(app, &title, &text);
                        }
                    }
                }
                c.save(&saved);
                c.set_problem(None);
            }
            401 => {
                // The PC was removed on the website.
                let _ = set_token(None);
                c.saved.lock().unwrap().account = None;
                return Err("this PC was unlinked on arkward.lol. Link it again to upload.".into());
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
                crate::updater::check_after_error(app);
            }
            _ => {
                crate::updater::check_after_error(app);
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
                    "the code expired. Click Link to arkward.lol to get a new one.".to_string(),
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
                        "the code expired. Click Link to arkward.lol to get a new one.".into(),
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

/// The player's answer for a roster: upload it (from now on, starting with its held login) or
/// skip it. Deleting a roster's data is done on the website, not here.
pub fn decide(app: &AppHandle, key: &str, action: &str) {
    let c = cloud(app);
    {
        let mut saved = c.saved.lock().unwrap();
        let Some(r) = saved.rosters.get_mut(key) else {
            return;
        };
        r.choice = Some(match action {
            "connect" => Choice::Connected,
            "decline" => Choice::Declined,
            _ => return,
        });
        c.save(&saved);
    }
    log::line(&format!("roster {action}"));
    if action == "connect" {
        flush(app);
    } else {
        c.drop_held(key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn msg(v: serde_json::Value) -> Option<String> {
        Told::read(&v)
            .and_then(|t| t.message())
            .map(|(_, text)| text)
    }

    fn snap(character: Option<&str>, list: &[&str], steps: usize) -> LoginSnapshot {
        let step = arkward_core::achievements::CompletedStep {
            achievement_id: 1_010_000,
            step: 1,
            completed_at: arkward_core::datetime::GameDateTime {
                year: 2026,
                month: 1,
                day: 1,
                hour: 0,
                minute: 0,
                second: 0,
                millisecond: 0,
            },
        };
        LoginSnapshot {
            owner: Some(7),
            completed: vec![step; steps],
            progress: None,
            character: character.map(String::from),
            roster_characters: list.iter().map(|n| n.to_string()).collect(),
            raw_payloads: Vec::new(),
            context_payloads: Vec::new(),
            first_ms: 0,
            last_ms: 0,
        }
    }

    fn roster(names: &[&str], steps: usize) -> Roster {
        let mut r = Roster::new();
        r.completed_steps = steps;
        for n in names {
            r.learn(n);
        }
        r
    }

    #[test]
    fn rosters_of_one_game_account_stay_apart() {
        let mut rosters = BTreeMap::new();
        rosters.insert("7".to_string(), roster(&["Main", "Second"], 3000));
        rosters.insert("7-2".to_string(), roster(&["Alt"], 300));
        rosters.insert("8".to_string(), roster(&["Other"], 10));
        let key = |s: &LoginSnapshot| roster_key_for(&rosters, "7", s);
        assert_eq!(key(&snap(Some("alt"), &[], 300)).as_deref(), Some("7-2"));
        assert_eq!(
            key(&snap(Some("New"), &["Second"], 3000)).as_deref(),
            Some("7")
        );
        // A character no roster has: a new roster, with its own consent.
        assert_eq!(key(&snap(Some("Fresh"), &[], 1)), None);
        // One made since the roster's last character list: by achievements, its roster.
        assert_eq!(key(&snap(Some("Fresh"), &[], 3010)).as_deref(), Some("7"));
        assert_eq!(key(&snap(Some("Fresh"), &[], 310)).as_deref(), Some("7-2"));
        // Not near any roster's size: a new roster.
        assert_eq!(key(&snap(Some("Fresh"), &[], 1500)), None);
        assert_eq!(new_roster_key(&rosters, "7"), "7-3");
        assert_eq!(new_roster_key(&rosters, "9"), "9");
        // No names: the biggest roster whose steps the login still has.
        assert_eq!(key(&snap(None, &[], 3005)).as_deref(), Some("7"));
        assert_eq!(key(&snap(None, &[], 305)).as_deref(), Some("7-2"));
        assert_eq!(owner_of("7-2"), "7");
    }

    #[test]
    fn tells_what_an_upload_changed() {
        assert_eq!(
            msg(json!({ "id": 4, "created": true, "main": "Alpha", "added": ["Alpha"] }))
                .as_deref(),
            Some("Alpha's roster was registered as a new roster with Alpha.")
        );
        let many: Vec<String> = (0..15).map(|i| format!("C{i}")).collect();
        assert_eq!(
            msg(json!({ "id": 4, "created": true, "main": "C0", "added": many })).as_deref(),
            Some("C0's roster was registered as a new roster with 15 characters.")
        );
        assert_eq!(
            msg(json!({ "id": 4, "created": false, "main": "Alpha", "added": ["Beta", "Gamma"] }))
                .as_deref(),
            Some("Beta and Gamma were added to Alpha's roster.")
        );
        assert_eq!(
            msg(json!({ "id": 4, "created": false, "main": "Alpha", "added": [] })),
            None
        );
        assert_eq!(msg(json!({ "outcome": "late" })), None);
    }
}
