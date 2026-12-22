//! Signed automatic updates.
//!
//! Checks the update manifest (`latest.json` of the newest published GitHub release, see
//! `tauri.conf.json`) shortly after start and then every few hours. A newer version is downloaded
//! and its signature verified against the public key built into the app; an update that isn't
//! signed with Arkward's private key is rejected. It is installed right away when the game isn't
//! running, otherwise as soon as the game closes, or when the user picks "Restart to update" in the
//! tray menu. The installer runs per user and silently apart from a progress bar.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use tauri::menu::MenuItem;
use tauri::{AppHandle, Manager, Wry};
use tauri_plugin_updater::{Update, UpdaterExt};

const FIRST_CHECK_DELAY: Duration = Duration::from_secs(20);
const CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);
/// At most this often, a failed upload makes the app look for a newer version.
const ERROR_CHECK_INTERVAL: Duration = Duration::from_secs(30 * 60);

pub struct UpdateState {
    /// A downloaded, signature-checked update waiting to be installed.
    ready: Mutex<Option<(Update, Vec<u8>)>>,
    checking: AtomicBool,
    menu_item: MenuItem<Wry>,
    last_error_check: Mutex<Option<Instant>>,
}

impl UpdateState {
    pub fn new(menu_item: MenuItem<Wry>) -> Self {
        Self {
            ready: Mutex::new(None),
            checking: AtomicBool::new(false),
            menu_item,
            last_error_check: Mutex::new(None),
        }
    }

    /// Version of the update waiting to be installed, if any.
    pub fn ready_version(&self) -> Option<String> {
        self.ready
            .lock()
            .unwrap()
            .as_ref()
            .map(|(u, _)| u.version.clone())
    }
}

/// Starts the periodic checks. Release builds only: a dev build must not replace itself.
pub fn spawn(app: AppHandle) {
    if cfg!(debug_assertions) {
        return;
    }
    tauri::async_runtime::spawn(async move {
        tokio_sleep(FIRST_CHECK_DELAY).await;
        loop {
            check(&app).await;
            tokio_sleep(CHECK_INTERVAL).await;
        }
    });
}

/// arkward.lol refused or failed an upload. That is often fixed in a newer version (the server
/// moved on, or a bug was fixed), so look for one now instead of at the next regular check. A
/// found update is offered in the window like any other.
pub fn check_after_error(app: &AppHandle) {
    if cfg!(debug_assertions) {
        return;
    }
    {
        let state = app.state::<UpdateState>();
        let mut last = state.last_error_check.lock().unwrap();
        if last.is_some_and(|t| t.elapsed() < ERROR_CHECK_INTERVAL) {
            return;
        }
        *last = Some(Instant::now());
    }
    crate::log::line("upload failed: checking for a newer version");
    let app = app.clone();
    tauri::async_runtime::spawn(async move { check(&app).await });
}

/// Tray menu entry: installs a ready update, otherwise checks now.
pub fn menu_clicked(app: &AppHandle) {
    if app.state::<UpdateState>().ready_version().is_some() {
        install(app);
    } else {
        let app = app.clone();
        tauri::async_runtime::spawn(async move { check(&app).await });
    }
}

/// Called on every status change: installs a waiting update once the game is closed, so an
/// update never interrupts reading a login.
pub fn game_activity_changed(app: &AppHandle, game_active: bool) {
    if !game_active && app.state::<UpdateState>().ready_version().is_some() {
        install(app);
    }
}

async fn check(app: &AppHandle) {
    let state = app.state::<UpdateState>();
    if state.ready_version().is_some() || state.checking.swap(true, Ordering::SeqCst) {
        return;
    }
    let _ = state.menu_item.set_text("Checking for updates…");
    let result = find_and_download(app).await;
    state.checking.store(false, Ordering::SeqCst);
    match result {
        Ok(Some((update, bytes))) => {
            let version = update.version.clone();
            crate::log::line(&format!("update v{version} downloaded and verified"));
            *state.ready.lock().unwrap() = Some((update, bytes));
            let _ = state
                .menu_item
                .set_text(format!("Restart to update to v{version}"));
            crate::update_ready(app, &version);
            let idle = !crate::game_active(app);
            if idle {
                install(app);
            }
        }
        Ok(None) => {
            let _ = state.menu_item.set_text(format!(
                "Up to date (v{}) · check again",
                env!("CARGO_PKG_VERSION")
            ));
        }
        Err(e) => {
            log_error(&e);
            let _ = state.menu_item.set_text("Update check failed · try again");
        }
    }
}

async fn find_and_download(app: &AppHandle) -> Result<Option<(Update, Vec<u8>)>, String> {
    let updater = app.updater().map_err(|e| e.to_string())?;
    let Some(update) = updater.check().await.map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    // `download` verifies the signature and fails if it doesn't match.
    let bytes = update
        .download(|_, _| {}, || {})
        .await
        .map_err(|e| e.to_string())?;
    Ok(Some((update, bytes)))
}

fn install(app: &AppHandle) {
    let state = app.state::<UpdateState>();
    let Some((update, bytes)) = state.ready.lock().unwrap().take() else {
        return;
    };
    let _ = state.menu_item.set_text("Installing update…");
    crate::log::line(&format!("installing update v{}", update.version));
    // On Windows this starts the installer and exits the app; the installer starts the new
    // version when it's done.
    if let Err(e) = update.install(&bytes) {
        log_error(&e.to_string());
        let _ = state.menu_item.set_text("Update failed · try again");
    }
}

fn log_error(e: &str) {
    crate::log::line(&format!("updater: {e}"));
}

async fn tokio_sleep(d: Duration) {
    // tauri's async runtime is tokio; a plain thread sleep inside a blocking task avoids
    // depending on tokio directly.
    let _ = tauri::async_runtime::spawn_blocking(move || std::thread::sleep(d)).await;
}
