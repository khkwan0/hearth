use crate::hub::{Device, Hub};
use serde_json::json;
use std::sync::Mutex;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Wry};

/// Keeps the tray icon alive and rebuilds its menu as lights appear.
pub struct Tray {
    #[allow(dead_code)]
    icon: TrayIcon<Wry>,
    menu: Menu<Wry>,
    last: Mutex<String>,
}

impl Tray {
    pub fn install(app: &AppHandle, hub: Hub) -> tauri::Result<()> {
        let menu = Menu::new(app)?;
        let icon = tauri::image::Image::from_bytes(include_bytes!("../icons/tray.png"))?;
        let handler_hub = hub.clone();
        let tray_icon = TrayIconBuilder::with_id("hearth")
            .icon(icon)
            .tooltip("Hearth")
            .menu(&menu)
            .show_menu_on_left_click(false)
            .on_menu_event(move |app, event| on_menu(app, &handler_hub, event.id.as_ref()))
            .on_tray_icon_event(|icon, event| {
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
                | TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                } = event
                {
                    reveal(icon.app_handle());
                }
            })
            .build(app)?;

        let tray = Self {
            icon: tray_icon,
            menu,
            last: Mutex::new(String::new()),
        };
        tray.sync(&hub.snapshot());
        app.manage(tray);
        Ok(())
    }

    pub fn sync(&self, devices: &[Device]) {
        let mut ordered = devices.to_vec();
        ordered.sort_by(|a, b| display_name(a).cmp(&display_name(b)).then(a.ip.cmp(&b.ip)));
        let signature = ordered
            .iter()
            .map(|device| {
                format!(
                    "{}|{}|{}|{}|{}",
                    device.id, device.name, device.power, device.link, device.ip
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        let mut last = self.last.lock().unwrap_or_else(|err| err.into_inner());
        if *last == signature {
            return;
        }
        if rebuild(&self.menu, &ordered).is_ok() {
            *last = signature;
        }
    }
}

fn rebuild(menu: &Menu<Wry>, devices: &[Device]) -> tauri::Result<()> {
    let existing = menu.items().unwrap_or_default();
    for _ in 0..existing.len() {
        if menu.remove_at(0).ok().flatten().is_none() {
            break;
        }
    }

    let app = menu.app_handle();
    let lights: Vec<&Device> = devices.iter().filter(|device| supports_power(device)).collect();
    let has_lights = !lights.is_empty();
    let open = MenuItem::with_id(app, "open", "Open Hearth", true, None::<&str>)?;
    let all_on = MenuItem::with_id(app, "all-on", "Turn all on", has_lights, None::<&str>)?;
    let all_off = MenuItem::with_id(app, "all-off", "Turn all off", has_lights, None::<&str>)?;
    let sep_top = PredefinedMenuItem::separator(app)?;
    let sep_mid = PredefinedMenuItem::separator(app)?;
    let sep_bottom = PredefinedMenuItem::separator(app)?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;

    menu.append_items(&[&open, &sep_top, &all_on, &all_off, &sep_mid])?;
    if lights.is_empty() {
        let empty = MenuItem::with_id(app, "empty", "No devices yet", false, None::<&str>)?;
        menu.append(&empty)?;
    } else {
        for device in lights {
            let item = MenuItem::with_id(
                app,
                format!("device:{}", device.id),
                light_label(device),
                true,
                None::<&str>,
            )?;
            menu.append(&item)?;
        }
    }
    menu.append_items(&[&sep_bottom, &quit])?;
    Ok(())
}

fn on_menu(app: &AppHandle, hub: &Hub, id: &str) {
    match id {
        "open" => reveal(app),
        "quit" => app.exit(0),
        "all-on" => set_all(hub, true),
        "all-off" => set_all(hub, false),
        other => {
            if let Some(device_id) = other.strip_prefix("device:") {
                toggle_one(hub, device_id);
            }
        }
    }
}

fn set_all(hub: &Hub, on: bool) {
    let power = if on { "on" } else { "off" };
    for device in hub.snapshot() {
        if supports_power(&device) {
            let _ = hub.send_command(&device.id, "set_power", json!([power, "smooth", 300]));
        }
    }
}

fn toggle_one(hub: &Hub, id: &str) {
    let Some(device) = hub.snapshot().into_iter().find(|device| device.id == id) else {
        return;
    };
    if !supports_power(&device) {
        return;
    }
    let power = if device.power == "on" { "off" } else { "on" };
    let _ = hub.send_command(&device.id, "set_power", json!([power, "smooth", 300]));
}

fn supports_power(device: &Device) -> bool {
    device.support.is_empty() || device.support.iter().any(|method| method == "set_power")
}

fn reveal(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

fn kind_noun(kind: &str) -> &'static str {
    match kind {
        "plug" => "Plug",
        "tv" => "TV",
        "printer" => "Printer",
        _ => "Light",
    }
}

fn display_name(device: &Device) -> String {
    let name = device.name.trim();
    if !name.is_empty() {
        return name.to_string();
    }
    match device.ip.rsplit('.').next() {
        Some(tail) if !tail.is_empty() => format!("{} {tail}", kind_noun(&device.kind)),
        _ => kind_noun(&device.kind).into(),
    }
}

fn light_label(device: &Device) -> String {
    let state = if device.link == "offline" {
        "Offline"
    } else if device.power == "on" {
        "On"
    } else {
        "Off"
    };
    format!("{} · {state}", display_name(device)).replace('&', "&&")
}
