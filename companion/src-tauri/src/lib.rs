//! Arkward Companion: the Windows tray app.
//!
//! Tray-first: no window exists until the user opens one, and closing it destroys it again, so
//! the browser engine only runs while a window is visible. Closing the last window keeps the app
//! running in the tray; only "Quit" exits.
//!
//! The nineveh connection runs on its own thread (see `nineveh.rs`); its events update the shared
//! [`Status`], the tray (icon in colour only while connected, menu text, tooltip) and any open
//! window (event `status`).

mod nineveh;
mod updater;

use std::collections::BTreeSet;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder, Wry};

const MAIN_WINDOW: &str = "main";
const TRAY: &str = "main";

/// What the tray app is doing right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncState {
    /// nineveh (from LOA Logs) isn't reachable on its IPC port.
    WaitingForLoaLogs,
    /// nineveh is running but didn't accept our connection.
    Refused,
    /// Handshake accepted: packet copies are arriving.
    Connected,
}

/// The last character login's achievement list.
#[derive(Debug, Clone, Serialize)]
pub struct SyncSummary {
    pub completed_steps: usize,
    pub achievements: usize,
    pub in_progress: usize,
    /// When it arrived, Unix milliseconds.
    pub at_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Status {
    pub state: SyncState,
    pub label: String,
    pub detail: String,
    pub game_connections: usize,
    pub last_sync: Option<SyncSummary>,
    /// A downloaded update waiting to be installed (installs once the game is closed).
    pub update_ready: Option<String>,
    pub app_version: &'static str,
    pub nineveh_port: u16,
}

impl Status {
    fn new(port: u16) -> Self {
        let mut s = Status {
            state: SyncState::WaitingForLoaLogs,
            label: String::new(),
            detail: String::new(),
            game_connections: 0,
            last_sync: None,
            update_ready: None,
            app_version: env!("CARGO_PKG_VERSION"),
            nineveh_port: port,
        };
        s.relabel(None);
        s
    }

    fn relabel(&mut self, refused_reason: Option<String>) {
        let (label, detail) = match self.state {
            SyncState::WaitingForLoaLogs => (
                "Waiting for LOA Logs…".to_string(),
                format!(
                    "Start LOA Logs before the game. Arkward connects to it on port {}.",
                    self.nineveh_port
                ),
            ),
            SyncState::Refused => (
                "LOA Logs refused the connection".to_string(),
                format!(
                    "{}. Retrying every 15 seconds.",
                    refused_reason.unwrap_or_default()
                ),
            ),
            SyncState::Connected => {
                let label = match &self.last_sync {
                    Some(s) => format!("Connected · synced {} steps", thousands(s.completed_steps)),
                    None => "Connected to LOA Logs".to_string(),
                };
                let detail = if self.game_connections > 0 {
                    "Game detected. Your achievements are read when you log in to a character."
                } else {
                    "Start the game and log in to a character to read your achievements."
                };
                (label, detail.to_string())
            }
        };
        self.label = label;
        self.detail = detail;
    }
}

fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

struct AppState {
    status: Mutex<Status>,
    status_item: MenuItem<Wry>,
    icon_connected: Image<'static>,
    icon_idle: Image<'static>,
}

/// The app icon in grey and a little faded: shown while not connected.
fn idle_icon(icon: &Image<'_>) -> Image<'static> {
    let mut rgba = icon.rgba().to_vec();
    for px in rgba.as_chunks_mut::<4>().0 {
        let grey = ((px[0] as u32 * 30 + px[1] as u32 * 59 + px[2] as u32 * 11) / 100) as u8;
        px[0] = grey;
        px[1] = grey;
        px[2] = grey;
        px[3] = (px[3] as u32 * 3 / 5) as u8;
    }
    Image::new_owned(rgba, icon.width(), icon.height())
}

#[tauri::command]
fn get_status(state: tauri::State<'_, AppState>) -> Status {
    state.status.lock().unwrap().clone()
}

/// Current number of game connections nineveh reports (0 when not connected).
pub(crate) fn game_connections(app: &AppHandle) -> usize {
    app.state::<AppState>()
        .status
        .lock()
        .unwrap()
        .game_connections
}

/// Called by the updater once an update is downloaded and verified.
pub(crate) fn update_ready(app: &AppHandle, version: &str) {
    let status = {
        let state = app.state::<AppState>();
        let mut st = state.status.lock().unwrap();
        st.update_ready = Some(version.to_string());
        st.clone()
    };
    let _ = app.emit("status", &status);
}

fn apply(app: &AppHandle, event: nineveh::Event) {
    let state = app.state::<AppState>();
    let connections_before = state.status.lock().unwrap().game_connections;
    let status = {
        let mut st = state.status.lock().unwrap();
        let mut reason = None;
        match event {
            nineveh::Event::Disconnected => {
                st.state = SyncState::WaitingForLoaLogs;
                st.game_connections = 0;
            }
            nineveh::Event::Refused(r) => {
                st.state = SyncState::Refused;
                reason = Some(r);
            }
            nineveh::Event::Connected { game_connections } => {
                st.state = SyncState::Connected;
                st.game_connections = game_connections;
            }
            nineveh::Event::GameConnections(n) => st.game_connections = n,
            nineveh::Event::Login(snap) => {
                let achievements: BTreeSet<u32> =
                    snap.completed.iter().map(|s| s.achievement_id).collect();
                st.last_sync = Some(SyncSummary {
                    completed_steps: snap.completed.len(),
                    achievements: achievements.len(),
                    in_progress: snap.progress.as_ref().map_or(0, |p| p.entries.len()),
                    at_ms: SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map_or(0, |d| d.as_millis() as u64),
                });
            }
        }
        st.relabel(reason);
        st.clone()
    };

    let _ = state.status_item.set_text(&status.label);
    if let Some(tray) = app.tray_by_id(TRAY) {
        let _ = tray.set_tooltip(Some(format!("Arkward Companion: {}", status.label)));
        let icon = if status.state == SyncState::Connected {
            state.icon_connected.clone()
        } else {
            state.icon_idle.clone()
        };
        let _ = tray.set_icon(Some(icon));
    }
    let _ = app.emit("status", &status);
    if status.game_connections != connections_before || status.state != SyncState::Connected {
        updater::game_connections_changed(app, status.game_connections);
    }
}

fn open_main_window(app: &AppHandle) -> tauri::Result<()> {
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        window.unminimize()?;
        window.show()?;
        window.set_focus()?;
        return Ok(());
    }
    WebviewWindowBuilder::new(app, MAIN_WINDOW, WebviewUrl::App("index.html".into()))
        .title("Arkward Companion")
        .inner_size(480.0, 560.0)
        .min_inner_size(400.0, 480.0)
        .build()?;
    Ok(())
}

pub fn run() {
    tauri::Builder::default()
        // A second launch (e.g. from the Start menu) just opens the window of the running app.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            let _ = open_main_window(app);
        }))
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(|app| {
            let port = arkward_core::ipc::DEFAULT_PORT;
            let initial = Status::new(port);
            let status = MenuItem::with_id(app, "status", &initial.label, false, None::<&str>)?;
            let update = MenuItem::with_id(app, "update", "Check for updates", true, None::<&str>)?;
            let open = MenuItem::with_id(app, "open", "Open Arkward", true, None::<&str>)?;
            let quit =
                MenuItem::with_id(app, "quit", "Quit Arkward Companion", true, None::<&str>)?;
            let separator = PredefinedMenuItem::separator(app)?;
            let menu = Menu::with_items(app, &[&status, &separator, &open, &update, &quit])?;

            let icon = app.default_window_icon().ok_or("missing app icon")?;
            let icon_connected =
                Image::new_owned(icon.rgba().to_vec(), icon.width(), icon.height());
            let icon_idle = idle_icon(icon);
            TrayIconBuilder::with_id(TRAY)
                .icon(icon_idle.clone())
                .tooltip(format!("Arkward Companion: {}", initial.label))
                .menu(&menu)
                .on_menu_event(|app, event| match event.id().as_ref() {
                    "open" => {
                        let _ = open_main_window(app);
                    }
                    "update" => updater::menu_clicked(app),
                    "quit" => app.exit(0),
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::DoubleClick {
                        button: MouseButton::Left,
                        ..
                    }
                    | TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        let _ = open_main_window(tray.app_handle());
                    }
                })
                .build(app)?;

            app.manage(AppState {
                status: Mutex::new(initial),
                status_item: status,
                icon_connected,
                icon_idle,
            });
            app.manage(updater::UpdateState::new(update));
            updater::spawn(app.handle().clone());
            let handle = app.handle().clone();
            nineveh::spawn(port, move |event| apply(&handle, event));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![get_status])
        .build(tauri::generate_context!())
        .expect("failed to start Arkward Companion")
        .run(|_app, event| {
            // Closing the last window must not quit: the app lives in the tray.
            // `app.exit(0)` from the menu passes an exit code, so it still goes through.
            if let RunEvent::ExitRequested {
                api, code: None, ..
            } = event
            {
                api.prevent_exit();
            }
        });
}
