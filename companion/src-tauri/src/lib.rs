//! Arkward Companion: the Windows tray app.
//!
//! Tray-first: no window exists until the user opens one, and closing it destroys it again, so
//! the browser engine only runs while a window is visible. Closing the last window keeps the app
//! running in the tray; only "Quit" exits.
//!
//! Milestone 1: tray, menu and status window. The nineveh connection comes once the handshake
//! format is captured (see docs/protocol.md).

use serde::Serialize;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder};

const MAIN_WINDOW: &str = "main";

/// What the tray app is doing right now, shown in the tray menu and the status window.
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncState {
    /// nineveh (from LOA Logs) isn't reachable on its IPC port.
    WaitingForLoaLogs,
}

impl SyncState {
    fn label(self) -> &'static str {
        match self {
            SyncState::WaitingForLoaLogs => "Waiting for LOA Logs…",
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Status {
    pub state: SyncState,
    pub label: &'static str,
    pub app_version: &'static str,
    pub nineveh_port: u16,
}

#[tauri::command]
fn get_status() -> Status {
    let state = SyncState::WaitingForLoaLogs;
    Status {
        state,
        label: state.label(),
        app_version: env!("CARGO_PKG_VERSION"),
        nineveh_port: arkward_core::ipc::DEFAULT_PORT,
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
        .setup(|app| {
            let status = MenuItem::with_id(
                app,
                "status",
                SyncState::WaitingForLoaLogs.label(),
                false,
                None::<&str>,
            )?;
            let open = MenuItem::with_id(app, "open", "Open Arkward", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit Arkward Companion", true, None::<&str>)?;
            let separator = PredefinedMenuItem::separator(app)?;
            let menu = Menu::with_items(app, &[&status, &separator, &open, &quit])?;

            let icon = app
                .default_window_icon()
                .cloned()
                .ok_or("missing app icon")?;
            TrayIconBuilder::with_id("main")
                .icon(icon)
                .tooltip("Arkward Companion")
                .menu(&menu)
                .on_menu_event(|app, event| match event.id().as_ref() {
                    "open" => {
                        let _ = open_main_window(app);
                    }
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
