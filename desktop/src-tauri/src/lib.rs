mod atv;
mod discovery;
mod drivers;
mod hub;
mod lan;
mod mcp;
mod media;
mod protocol;
mod tray;

use hub::{Device, DiscoveryStatus, Hub};
use serde_json::Value;
use tauri::{Manager, WindowEvent};

#[tauri::command]
fn devices_snapshot(hub: tauri::State<Hub>) -> Vec<Device> {
    hub.snapshot()
}

#[tauri::command]
fn discovery_status(hub: tauri::State<Hub>) -> DiscoveryStatus {
    hub.discovery_status()
}

#[tauri::command]
fn scan_now(hub: tauri::State<Hub>) {
    hub.request_scan();
}

#[tauri::command]
async fn add_device(hub: tauri::State<'_, Hub>, ip: String, port: Option<u16>) -> Result<String, String> {
    hub.add_by_address(&ip, port.unwrap_or(0)).await
}

#[tauri::command]
fn command(
    hub: tauri::State<Hub>,
    id: String,
    method: String,
    params: Value,
) -> Result<(), String> {
    hub.send_command(&id, &method, params)
}

/// KWin names this window after the executable (`hearth-desktop`) and Plasma
/// loads that desktop file. The icon has to be a theme name; a file path, or a
/// desktop file under the GTK id, falls back to the Wayland logo.
#[cfg(target_os = "linux")]
fn install_taskbar_icon() {
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(std::path::PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
        .or_else(|| {
            std::env::var_os("HOME").map(|home| std::path::PathBuf::from(home).join(".local/share"))
        });
    let Some(data) = data else {
        return;
    };
    let sizes = [
        ("16", include_bytes!("../icons/16x16.png").as_slice()),
        ("22", include_bytes!("../icons/22x22.png").as_slice()),
        ("32", include_bytes!("../icons/32x32.png").as_slice()),
        ("48", include_bytes!("../icons/48x48.png").as_slice()),
        ("64", include_bytes!("../icons/64x64.png").as_slice()),
        ("128", include_bytes!("../icons/128x128.png").as_slice()),
        ("256", include_bytes!("../icons/256x256.png").as_slice()),
        ("512", include_bytes!("../icons/icon.png").as_slice()),
    ];
    for (size, bytes) in sizes {
        let dir = data.join(format!("icons/hicolor/{size}x{size}/apps"));
        if std::fs::create_dir_all(&dir).is_err() || std::fs::write(dir.join("hearth.png"), bytes).is_err() {
            return;
        }
    }
    let apps = data.join("applications");
    if std::fs::create_dir_all(&apps).is_err() {
        return;
    }
    let program = std::env::current_exe().unwrap_or_else(|_| std::path::PathBuf::from("hearth-desktop"));
    let class = program
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("hearth-desktop");
    let entry = format!(
        "[Desktop Entry]\nType=Application\nName=Hearth\nComment=Lights and plugs on this network\nExec={exec}\nIcon=hearth\nStartupWMClass={class}\n",
        exec = program.display(),
    );
    if std::fs::write(apps.join(format!("{class}.desktop")), entry).is_err() {
        return;
    }
    let _ = std::fs::remove_file(apps.join("local.hearth.desktop.desktop"));
    // The window is mapped immediately after this, so the cache has to be
    // rebuilt before Plasma looks the icon up.
    for cache in ["kbuildsycoca6", "kbuildsycoca5"] {
        let ran = std::process::Command::new(cache)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        if ran.is_ok() {
            break;
        }
    }
}

pub fn mcp_stdio() {
    mcp::serve_stdio();
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    #[cfg(target_os = "linux")]
    install_taskbar_icon();
    tauri::Builder::default()
        .setup(|app| {
            if let Some(window) = app.get_webview_window("main") {
                if let Ok(icon) = tauri::image::Image::from_bytes(include_bytes!("../icons/128x128.png")) {
                    let _ = window.set_icon(icon);
                }
            }
            let (hub, scan_tx) = Hub::new(app.handle().clone());
            let yeelight_scans = scan_tx.subscribe();
            let lan_scans = scan_tx.subscribe();
            app.manage(hub.clone());
            if let Err(err) = tray::Tray::install(app.handle(), hub.clone()) {
                eprintln!("hearth: tray icon was not created: {err}");
            }
            let yeelight_hub = hub.clone();
            tauri::async_runtime::spawn(async move {
                discovery::run(yeelight_hub, yeelight_scans).await;
            });
            tauri::async_runtime::spawn(async move {
                lan::run(hub, lan_scans).await;
            });
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            devices_snapshot,
            discovery_status,
            scan_now,
            add_device,
            command
        ])
        .run(tauri::generate_context!())
        .expect("error while running hearth");
}
