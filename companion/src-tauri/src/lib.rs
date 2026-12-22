//! Arkward Companion: the Windows tray app.
//!
//! Tray-first: no window exists until the user opens one, and closing it destroys it again, so
//! the browser engine only runs while a window is visible. Closing the last window keeps the app
//! running in the tray; only "Quit" exits.
//!
//! Reading runs on its own thread (see `capture.rs`): it captures, with Npcap, the loopback
//! packets nineveh sends to LOA Logs. Its events update the shared [`Status`], the tray (icon in
//! colour only while connected, menu text, tooltip) and any open window (event `status`).

mod capture;
mod cloud;
mod log;
mod updater;

use std::collections::BTreeSet;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tauri::image::Image;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, RunEvent, WebviewUrl,
    WebviewWindowBuilder, Wry,
};

const MAIN_WINDOW: &str = "main";
const TRAY: &str = "main";

/// What the tray app is doing right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncState {
    /// Npcap isn't installed: nothing can be read.
    NpcapMissing,
    /// Npcap is installed but capturing doesn't work.
    CaptureFailed,
    /// Capturing works, but LOA Logs isn't running or not connected to nineveh yet.
    WaitingForLoaLogs,
    /// LOA Logs is connected to nineveh and its traffic is being read.
    Connected,
}

/// The last character login's achievement list.
#[derive(Debug, Clone, Serialize)]
pub struct SyncSummary {
    /// The character that logged in, when the app could read it.
    pub character: Option<String>,
    pub completed_steps: usize,
    pub achievements: usize,
    pub in_progress: usize,
    /// When it arrived, Unix milliseconds.
    pub at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum CaptureState {
    Starting,
    Missing,
    Failed(String),
    Running,
}

#[derive(Debug, Clone, Serialize)]
pub struct Status {
    pub state: SyncState,
    pub label: String,
    pub detail: String,
    /// The game is running (nineveh forwarded game packets recently).
    pub game_active: bool,
    pub last_sync: Option<SyncSummary>,
    /// A downloaded update waiting to be installed (installs once the game is closed).
    pub update_ready: Option<String>,
    pub app_version: &'static str,
    pub nineveh_port: u16,
    /// arkward.lol: pairing, rosters, uploads. Filled in when the status is sent.
    pub cloud: cloud::View,
    #[serde(skip)]
    capture: CaptureState,
    #[serde(skip)]
    nineveh: capture::Nineveh,
}

impl Status {
    fn new(port: u16) -> Self {
        let mut s = Status {
            state: SyncState::WaitingForLoaLogs,
            label: String::new(),
            detail: String::new(),
            game_active: false,
            last_sync: None,
            update_ready: None,
            app_version: env!("CARGO_PKG_VERSION"),
            nineveh_port: port,
            cloud: cloud::View::default(),
            capture: CaptureState::Starting,
            nineveh: capture::Nineveh::NotRunning,
        };
        s.relabel();
        s
    }

    fn relabel(&mut self) {
        use capture::Nineveh;
        let (state, label, detail) = match (&self.capture, self.nineveh) {
            (CaptureState::Missing, _) => (
                SyncState::NpcapMissing,
                "Npcap is needed".to_string(),
                "Arkward reads LOA Logs' traffic with Npcap, a free capture driver (Wireshark uses \
                 it too). Install it with the default options, then Arkward starts by itself."
                    .to_string(),
            ),
            (CaptureState::Failed(reason), _) => (
                SyncState::CaptureFailed,
                "Can't read LOA Logs' traffic".to_string(),
                format!("{reason} Arkward tries again every 10 seconds."),
            ),
            (CaptureState::Starting, _) => (
                SyncState::WaitingForLoaLogs,
                "Starting…".to_string(),
                String::new(),
            ),
            (CaptureState::Running, Nineveh::LoaLogsConnected) => {
                let label = match &self.last_sync {
                    Some(s) => format!("Connected · read {} steps", thousands(s.completed_steps)),
                    None => "Connected to LOA Logs".to_string(),
                };
                let detail = if self.game_active {
                    "Game detected. Your achievements are read when you log in to a character."
                } else {
                    "Start the game and log in to a character to read your achievements."
                };
                (SyncState::Connected, label, detail.to_string())
            }
            (CaptureState::Running, Nineveh::Starting) => (
                SyncState::WaitingForLoaLogs,
                "LOA Logs is starting…".to_string(),
                "LOA Logs' capture process is running, but LOA Logs isn't connected to it yet."
                    .to_string(),
            ),
            (CaptureState::Running, Nineveh::NotRunning) => (
                SyncState::WaitingForLoaLogs,
                "Waiting for LOA Logs…".to_string(),
                "Start LOA Logs before the game. Arkward reads your achievements from its traffic."
                    .to_string(),
            ),
        };
        self.state = state;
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

/// The status with the current arkward.lol part.
fn current_status(app: &AppHandle) -> Status {
    let mut s = app.state::<AppState>().status.lock().unwrap().clone();
    s.cloud = app.state::<cloud::Cloud>().view();
    s
}

/// Sends the current status to the window.
pub(crate) fn emit_status(app: &AppHandle) {
    let _ = app.emit("status", current_status(app));
}

#[tauri::command]
fn get_status(app: AppHandle) -> Status {
    current_status(&app)
}

/// The window's arkward.lol buttons. `key` names a roster to upload (connect) or skip (decline).
#[tauri::command]
fn cloud_action(app: AppHandle, action: &str, key: Option<String>) {
    match (action, key) {
        ("pair", _) => cloud::pair(&app),
        ("cancel", _) => cloud::cancel_pairing(&app),
        ("unpair", _) => cloud::unpair(&app),
        (a @ ("connect" | "decline"), Some(k)) => cloud::decide(&app, &k, a),
        _ => return,
    }
    emit_status(&app);
}

/// Whether the game is running (so an update must wait).
pub(crate) fn game_active(app: &AppHandle) -> bool {
    app.state::<AppState>().status.lock().unwrap().game_active
}

/// Opens one of a fixed set of addresses in the default browser. The window names the link; it
/// can't pass an address, so nothing in the page can open arbitrary URLs.
/// `roster:<key>` opens that roster's page; the address comes from what arkward.lol answered.
#[tauri::command]
fn open_link(app: AppHandle, link: &str) {
    if let Some(key) = link.strip_prefix("roster:") {
        if let Some(url) = cloud::roster_url(&app, key) {
            open_url(&url);
        }
        return;
    }
    let url = match link {
        "npcap" => "https://npcap.com/#download",
        "site" => "https://arkward.lol",
        _ => return,
    };
    open_url(url);
}

/// A Windows notification. Best effort: if notifications are off, the app's window still says it.
pub(crate) fn notify(app: &AppHandle, title: &str, body: &str) {
    use tauri_plugin_notification::NotificationExt;
    if let Err(e) = app.notification().builder().title(title).body(body).show() {
        log::line(&format!("couldn't show a notification: {e}"));
    }
}

/// Turns "Start with Windows" on or off, and ticks the tray menu item to match.
pub(crate) fn set_autostart(app: &AppHandle, on: bool) {
    use tauri_plugin_autostart::ManagerExt;
    let manager = app.autolaunch();
    let result = if on {
        manager.enable()
    } else {
        manager.disable()
    };
    if let Err(e) = result {
        log::line(&format!("couldn't change Start with Windows: {e}"));
    }
    let now = manager.is_enabled().unwrap_or(false);
    log::line(&format!(
        "start with Windows: {}",
        if now { "on" } else { "off" }
    ));
    if let Some(item) = app.try_state::<AutostartItem>() {
        let _ = item.0.set_checked(now);
    }
}

/// The tray's "Start with Windows" item.
struct AutostartItem(CheckMenuItem<tauri::Wry>);

/// Opens a folder in File Explorer.
pub(crate) fn open_in_explorer(target: impl AsRef<std::ffi::OsStr>) {
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer").arg(target).spawn();
    #[cfg(not(windows))]
    let _ = target;
}

/// Opens a web address in the default browser. Not through `explorer`: it mistakes an address
/// with a query string (`/pair?code=…`) for a path and opens a folder instead.
pub(crate) fn open_url(url: &str) {
    if !url.starts_with("https://") {
        return;
    }
    #[cfg(windows)]
    let _ = std::process::Command::new("rundll32")
        .args(["url.dll,FileProtocolHandler", url])
        .spawn();
}

/// The panel's "More" menu: the same actions as the tray menu.
#[tauri::command]
fn panel_action(app: AppHandle, action: &str) {
    match action {
        "update" => updater::menu_clicked(&app),
        "quit" => app.exit(0),
        // Minimise to tray: hide the window; the app keeps running in the tray.
        "hide" => {
            if let Some(w) = app.get_webview_window(MAIN_WINDOW) {
                let _ = w.hide();
            }
        }
        "logs" => {
            if let Some(dir) = log::dir(&app) {
                open_in_explorer(dir);
            }
        }
        _ => {}
    }
}

/// Without Npcap nothing can be read, so when it turns out to be missing the app says so by itself
/// (a notification, and the window with its Download button) instead of waiting to be opened from
/// the tray. The capture thread keeps checking, so this fires once, and once more when Npcap
/// shows up and capturing works. (Npcap installed wrongly, e.g. without loopback support, shows
/// up as a capture failure, which the window explains.)
fn npcap_prompt(app: &AppHandle, was_missing: bool, missing: bool, running: bool) {
    if missing && !was_missing {
        notify(
            app,
            "Arkward needs Npcap",
            "Install Npcap, a free capture driver, to let Arkward read your achievements. \
             Arkward starts by itself once it's installed.",
        );
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            let _ = open_panel(&handle, None);
        });
    } else if was_missing && running {
        notify(
            app,
            "Npcap found",
            "Arkward can read your achievements now. Log in to a character to sync them.",
        );
    }
}

/// Called by the updater once an update is downloaded and verified.
pub(crate) fn update_ready(app: &AppHandle, version: &str) {
    app.state::<AppState>().status.lock().unwrap().update_ready = Some(version.to_string());
    emit_status(app);
}

fn apply(app: &AppHandle, event: capture::Event) {
    if let capture::Event::Login(snap) = &event {
        cloud::login(app, snap);
    }
    let state = app.state::<AppState>();
    let (status, was_missing, running) = {
        let mut st = state.status.lock().unwrap();
        let was_missing = matches!(st.capture, CaptureState::Missing);
        match &event {
            capture::Event::Diag(text) => {
                log::line(text);
                return;
            }
            capture::Event::Login(snap) => log::line(&format!(
                "login read: {} completed steps, {} progress entries, character {}",
                snap.completed.len(),
                snap.progress.as_ref().map_or(0, |p| p.entries.len()),
                if snap.character.is_some() {
                    "known"
                } else {
                    "unknown"
                }
            )),
            other => log::line(&format!("{other:?}")),
        }
        match event {
            capture::Event::Diag(_) => unreachable!(),
            capture::Event::NpcapMissing => st.capture = CaptureState::Missing,
            capture::Event::CaptureFailed(r) => {
                st.capture = CaptureState::Failed(r);
                st.game_active = false;
            }
            capture::Event::Capturing => st.capture = CaptureState::Running,
            capture::Event::Nineveh(n) => st.nineveh = n,
            capture::Event::GameActive(a) => st.game_active = a,
            capture::Event::Login(snap) => {
                let achievements: BTreeSet<u32> =
                    snap.completed.iter().map(|s| s.achievement_id).collect();
                st.last_sync = Some(SyncSummary {
                    character: snap.character.clone(),
                    completed_steps: snap.completed.len(),
                    achievements: achievements.len(),
                    in_progress: snap.progress.as_ref().map_or(0, |p| p.entries.len()),
                    at_ms: SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map_or(0, |d| d.as_millis() as u64),
                });
            }
        }
        st.relabel();
        let running = matches!(st.capture, CaptureState::Running);
        (st.clone(), was_missing, running)
    };
    npcap_prompt(
        app,
        was_missing,
        status.state == SyncState::NpcapMissing,
        running,
    );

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
    emit_status(app);
    updater::game_activity_changed(app, status.game_active);
}

/// Panel size (logical pixels) and gap to the screen edge, like Windows' own tray flyouts.
const PANEL_WIDTH: f64 = 380.0;
const PANEL_HEIGHT: f64 = 480.0;
const PANEL_MARGIN: f64 = 12.0;

/// Where the panel goes: next to the tray icon, inside the screen's work area (so above a bottom
/// taskbar, below a top one).
fn panel_position(
    app: &AppHandle,
    tray_rect: Option<tauri::Rect>,
    size: PhysicalSize<u32>,
) -> Option<PhysicalPosition<i32>> {
    let rect = match tray_rect {
        Some(r) => r,
        None => app.tray_by_id(TRAY)?.rect().ok().flatten()?,
    };
    let pos = rect.position.to_physical::<f64>(1.0);
    let sz = rect.size.to_physical::<f64>(1.0);
    let (cx, cy) = (pos.x + sz.width / 2.0, pos.y + sz.height / 2.0);
    let monitor = app
        .monitor_from_point(cx, cy)
        .ok()
        .flatten()
        .or_else(|| app.primary_monitor().ok().flatten())?;
    let area = monitor.work_area();
    let (ax, ay) = (area.position.x, area.position.y);
    let (aw, ah) = (area.size.width as i32, area.size.height as i32);
    let (w, h) = (size.width as i32, size.height as i32);
    let m = (PANEL_MARGIN * monitor.scale_factor()) as i32;
    let x = (cx as i32 - w / 2).min(ax + aw - w - m).max(ax + m);
    let y = if cy as i32 > ay + ah / 2 {
        ay + ah - h - m
    } else {
        ay + m
    };
    Some(PhysicalPosition::new(x, y))
}

/// Shows the window, bringing it to the front. The first time, it opens next to the tray; after
/// that it stays wherever the user moved it.
fn open_panel(app: &AppHandle, tray_rect: Option<tauri::Rect>) -> tauri::Result<()> {
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        window.unminimize()?;
        window.show()?;
        window.set_focus()?;
        return Ok(());
    }
    let window = WebviewWindowBuilder::new(app, MAIN_WINDOW, WebviewUrl::App("index.html".into()))
        .title("Arkward Companion")
        .inner_size(PANEL_WIDTH, PANEL_HEIGHT)
        .resizable(false)
        .decorations(false)
        .shadow(true)
        .visible(false)
        .build()?;
    if let Some(pos) = window
        .outer_size()
        .ok()
        .and_then(|size| panel_position(app, tray_rect, size))
    {
        window.set_position(pos)?;
    }
    window.show()?;
    window.set_focus()?;

    Ok(())
}

pub fn run() {
    tauri::Builder::default()
        // A second launch (e.g. from the Start menu) just opens the window of the running app.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            let _ = open_panel(app, None);
        }))
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--autostart"]),
        ))
        .plugin(tauri_plugin_notification::init())
        .setup(|app| {
            if let Some(dir) = log::dir(app.handle()) {
                log::init(&dir);
            }
            log::line(&format!(
                "Arkward Companion {} started",
                env!("CARGO_PKG_VERSION")
            ));
            let port = arkward_core::ipc::DEFAULT_PORT;
            let initial = Status::new(port);
            let status = MenuItem::with_id(app, "status", &initial.label, false, None::<&str>)?;
            let update = MenuItem::with_id(app, "update", "Check for updates", true, None::<&str>)?;
            let open = MenuItem::with_id(app, "open", "Open Arkward", true, None::<&str>)?;
            let autostart = {
                use tauri_plugin_autostart::ManagerExt;
                let on = app.autolaunch().is_enabled().unwrap_or(false);
                CheckMenuItem::with_id(
                    app,
                    "autostart",
                    "Start with Windows",
                    true,
                    on,
                    None::<&str>,
                )?
            };
            let quit =
                MenuItem::with_id(app, "quit", "Quit Arkward Companion", true, None::<&str>)?;
            let separator = PredefinedMenuItem::separator(app)?;
            let menu = Menu::with_items(
                app,
                &[&status, &separator, &open, &autostart, &update, &quit],
            )?;

            // The tray gets the small icon drawn with a bolder outline: the app icon scaled down
            // is too thin to read at tray size.
            let icon = tauri::include_image!("icons/32x32.png");
            let icon_idle = idle_icon(&icon);
            let icon_connected = icon;
            TrayIconBuilder::with_id(TRAY)
                .icon(icon_idle.clone())
                .tooltip(format!("Arkward Companion: {}", initial.label))
                .menu(&menu)
                .on_menu_event(|app, event| match event.id().as_ref() {
                    "open" => {
                        let _ = open_panel(app, None);
                    }
                    "update" => updater::menu_clicked(app),
                    "autostart" => {
                        use tauri_plugin_autostart::ManagerExt;
                        let on = app.autolaunch().is_enabled().unwrap_or(false);
                        set_autostart(app, !on);
                    }
                    "quit" => app.exit(0),
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        rect,
                        ..
                    } = event
                    {
                        let _ = open_panel(tray.app_handle(), Some(rect));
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
            let data = app.path().app_data_dir()?;
            app.manage(cloud::Cloud::new(data));
            app.manage(AutostartItem(autostart));
            // Like LOA Logs' "Start with Windows", so it's running whenever the game is; on by
            // default, once. The tray menu turns it off for good.
            cloud::first_run_autostart(app.handle());
            cloud::spawn_retry(app.handle().clone());
            updater::spawn(app.handle().clone());
            let handle = app.handle().clone();
            capture::spawn(port, move |event| apply(&handle, event));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_status,
            open_link,
            panel_action,
            cloud_action
        ])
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
