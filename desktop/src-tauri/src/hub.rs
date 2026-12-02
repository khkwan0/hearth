use crate::atv::{self, Command as AtvCommand, Identity as AtvIdentity, State as AtvState};
use crate::drivers::{self, Sighting, Target};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use crate::protocol::{decode_name, hsv_to_rgb, pack_rgb, Advertisement};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::sync::{broadcast, mpsc, watch};

const OFFLINE_AFTER_MS: u64 = 25_000;
const GET_PROP: &str = "{\"id\":1,\"method\":\"get_prop\",\"params\":[\"power\",\"bright\",\"ct\",\"rgb\",\"hue\",\"sat\",\"color_mode\",\"name\"]}\r\n";

const ALLOWED: &[&str] = &[
    "set_power",
    "toggle",
    "set_bright",
    "set_rgb",
    "set_hsv",
    "set_ct_abx",
    "set_name",
    "pair",
    "key",
    "volume_up",
    "volume_down",
    "mute",
];

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    pub id: String,
    pub ip: String,
    pub port: u16,
    pub model: String,
    pub family: String,
    pub kind: String,
    pub fw_ver: String,
    pub support: Vec<String>,
    pub power: String,
    pub bright: u8,
    pub color_mode: u8,
    pub ct: u32,
    pub rgb: u32,
    pub hue: u16,
    pub sat: u8,
    pub name: String,
    pub connected: bool,
    pub link: String,
    pub last_seen_ms: u64,
    pub ports_checked: bool,
    pub services: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveryStatus {
    pub listening: bool,
    pub passive: bool,
    pub port: u16,
    pub last_scan_ms: u64,
    pub last_error: Option<String>,
    pub interfaces: Vec<String>,
}

struct Outbound {
    method: String,
    params: Value,
}

struct SessionCtrl {
    tx: mpsc::UnboundedSender<Outbound>,
    cancel: watch::Sender<bool>,
    addr: SocketAddr,
}

struct Inner {
    devices: HashMap<String, Device>,
    sessions: HashMap<String, SessionCtrl>,
}

#[derive(Default, Clone, Serialize, Deserialize)]
struct Secrets {
    #[serde(default)]
    hue: HashMap<String, HueCred>,
    #[serde(default)]
    bravia: HashMap<String, BraviaCred>,
    #[serde(default)]
    androidtv: HashMap<String, AtvCred>,
}

#[derive(Clone, Serialize, Deserialize)]
struct HueCred {
    ip: String,
    username: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct BraviaCred {
    cookie: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct AtvCred {
    cert: String,
    key: String,
    #[serde(default)]
    paired: bool,
}

#[derive(Clone)]
pub struct Hub {
    inner: Arc<Mutex<Inner>>,
    app: AppHandle,
    discovery: Arc<Mutex<DiscoveryStatus>>,
    scan_tx: broadcast::Sender<()>,
    secrets: Arc<Mutex<Secrets>>,
    secrets_path: PathBuf,
    scanned: Arc<Mutex<HashMap<String, u64>>>,
    atv_cmds: Arc<Mutex<HashMap<String, mpsc::UnboundedSender<AtvCommand>>>>,
    atv_pins: Arc<Mutex<HashMap<String, mpsc::UnboundedSender<String>>>>,
}

impl Hub {
    pub fn new(app: AppHandle) -> (Self, broadcast::Sender<()>) {
        let (scan_tx, _) = broadcast::channel(16);
        let secrets_path = secrets_path(&app);
        let hub = Self {
            inner: Arc::new(Mutex::new(Inner {
                devices: HashMap::new(),
                sessions: HashMap::new(),
            })),
            app,
            discovery: Arc::new(Mutex::new(DiscoveryStatus {
                listening: false,
                passive: false,
                port: 0,
                last_scan_ms: 0,
                last_error: None,
                interfaces: Vec::new(),
            })),
            scan_tx: scan_tx.clone(),
            secrets: Arc::new(Mutex::new(load_secrets(&secrets_path))),
            secrets_path,
            scanned: Arc::new(Mutex::new(HashMap::new())),
            atv_cmds: Arc::new(Mutex::new(HashMap::new())),
            atv_pins: Arc::new(Mutex::new(HashMap::new())),
        };
        hub.app.emit("discovery", hub.discovery_status()).ok();
        crate::mcp::publish(&hub.snapshot());
        (hub, scan_tx)
    }

    pub fn discovery_status(&self) -> DiscoveryStatus {
        self.discovery.lock().expect("discovery").clone()
    }

    pub fn snapshot(&self) -> Vec<Device> {
        let mut list: Vec<Device> = self.lock().devices.values().cloned().collect();
        list.sort_by(|a, b| a.ip.cmp(&b.ip).then(a.id.cmp(&b.id)));
        list
    }

    /// Private hosts that have not had their common ports checked in a few minutes.
    pub fn due_port_scans(&self) -> Vec<Ipv4Addr> {
        let now = now_ms();
        let scanned = self.scanned.lock().expect("scans");
        let mut ips = Vec::new();
        for device in self.snapshot() {
            if !is_lan_ip(&device.ip) || ips.iter().any(|ip: &Ipv4Addr| ip.to_string() == device.ip) {
                continue;
            }
            let recent = scanned
                .get(&device.ip)
                .is_some_and(|at| now.saturating_sub(*at) < 180_000);
            if !recent {
                if let Ok(ip) = device.ip.parse() {
                    ips.push(ip);
                }
            }
        }
        ips
    }

    pub fn mark_port_scan(&self, ip: &str) {
        self.scanned.lock().expect("scans").insert(ip.to_string(), now_ms());
    }

    pub fn remember_services(&self, ip: &str, services: Vec<String>) {
        let changed = {
            let mut inner = self.lock();
            let mut changed = false;
            for device in inner.devices.values_mut() {
                if device.ip != ip {
                    continue;
                }
                if !device.ports_checked || device.services != services {
                    device.ports_checked = true;
                    device.services = services.clone();
                    changed = true;
                }
            }
            changed
        };
        if changed {
            self.emit_devices();
        }
        self.consider_protocols(ip, &services);
    }

    pub fn request_scan(&self) {
        let _ = self.scan_tx.send(());
    }

    pub fn hue_user(&self, bridge_id: &str) -> Option<String> {
        self.secrets()
            .hue
            .get(bridge_id)
            .map(|cred| cred.username.clone())
    }

    pub fn hue_accounts(&self) -> Vec<(String, String, String)> {
        self.secrets()
            .hue
            .iter()
            .filter(|(_, cred)| !cred.username.is_empty() && !cred.ip.is_empty())
            .map(|(id, cred)| (id.clone(), cred.ip.clone(), cred.username.clone()))
            .collect()
    }

    pub fn refresh_targets(&self) -> Vec<Target> {
        self.snapshot()
            .into_iter()
            .filter(|device| {
                !matches!(
                    device.family.as_str(),
                    "yeelight" | "hue" | "hue-bridge" | "network" | "" | "bravia" | "androidtv"
                        | "printer"
                ) && !device.support.iter().any(|item| item == "locked")
            })
            .map(|device| target_of(&device))
            .collect()
    }

    pub fn set_listening(
        &self,
        passive: bool,
        port: u16,
        interfaces: Vec<String>,
        error: Option<String>,
    ) {
        let mut status = self.discovery.lock().expect("discovery");
        status.listening = error.is_none();
        status.passive = passive && error.is_none();
        status.port = port;
        status.interfaces = interfaces;
        status.last_error = error;
        if status.listening {
            status.last_scan_ms = now_ms();
        }
        let snapshot = status.clone();
        drop(status);
        self.app.emit("discovery", snapshot).ok();
    }

    pub fn note_scan(&self, interfaces: Vec<String>) {
        let mut status = self.discovery.lock().expect("discovery");
        status.last_scan_ms = now_ms();
        if !interfaces.is_empty() {
            status.interfaces = interfaces;
            status.last_error = None;
        } else {
            status.last_error = Some("Search packet could not be sent on any interface.".into());
        }
        let snapshot = status.clone();
        drop(status);
        self.app.emit("discovery", snapshot).ok();
    }

    pub fn ingest(&self, ad: Advertisement) {
        let Ok(addr) = format!("{}:{}", ad.ip, ad.port).parse::<SocketAddr>() else {
            return;
        };
        let mut carried_name = None;
        {
            let mut inner = self.lock();
            let stale: Vec<String> = inner
                .devices
                .iter()
                .filter(|(id, device)| {
                    device.ip == ad.ip
                        && id.as_str() != ad.id
                        && (device.family.is_empty() || device.family == "yeelight")
                })
                .map(|(id, _)| id.clone())
                .collect();
            for id in stale {
                if let Some(session) = inner.sessions.remove(&id) {
                    let _ = session.cancel.send(true);
                }
                if let Some(old) = inner.devices.remove(&id) {
                    if carried_name.is_none() && !old.name.is_empty() {
                        carried_name = Some(old.name);
                    }
                }
            }
            let is_new = !inner.devices.contains_key(&ad.id);
            let device = inner
                .devices
                .entry(ad.id.clone())
                .or_insert_with(|| blank_device(&ad.id, &ad.ip, ad.port));
            apply_ad(device, &ad);
            if device.name.is_empty() {
                if let Some(name) = carried_name {
                    device.name = name;
                }
            }
            if is_new {
                eprintln!("hearth: found {} at {}:{}", device.id, device.ip, device.port);
            }
        }
        self.ensure_session(&ad.id, addr);
        self.emit_devices();
    }

    pub fn add_manual(&self, ip: &str, port: u16) -> Result<String, String> {
        let ip_addr: Ipv4Addr = ip
            .trim()
            .parse()
            .map_err(|_| "Enter an IPv4 address, such as 192.168.1.23.".to_string())?;
        if port == 0 {
            return Err("Enter a port between 1 and 65535.".into());
        }
        let ip = ip_addr.to_string();
        let addr: SocketAddr = format!("{ip}:{port}")
            .parse()
            .map_err(|_| "That address could not be used.".to_string())?;

        let id = {
            let mut inner = self.lock();
            if let Some(existing) = inner.devices.values().find(|device| {
                device.ip == ip && (device.family.is_empty() || device.family == "yeelight")
            }) {
                let id = existing.id.clone();
                if let Some(device) = inner.devices.get_mut(&id) {
                    device.port = port;
                    device.last_seen_ms = now_ms();
                    if !device.connected {
                        device.link = "discovered".into();
                    }
                }
                id
            } else {
                let id = format!("ip:{ip}");
                inner
                    .devices
                    .insert(id.clone(), blank_device(&id, &ip, port));
                id
            }
        };
        self.restart_session(&id, addr);
        self.emit_devices();
        Ok(id)
    }

    pub async fn add_by_address(&self, ip: &str, port: u16) -> Result<String, String> {
        let ip_addr: Ipv4Addr = ip
            .trim()
            .parse()
            .map_err(|_| "Enter an IPv4 address, such as 192.168.1.23.".to_string())?;
        if port == 55443 {
            return self.add_manual(&ip_addr.to_string(), 55443);
        }
        match drivers::probe(ip_addr, port).await {
            Ok(sight) => self.adopt_probed(ip_addr, port, sight),
            Err(_) if port == 0 => self.add_manual(&ip_addr.to_string(), 55443),
            Err(err) => Err(err),
        }
    }

    fn adopt_probed(&self, ip: Ipv4Addr, port: u16, sight: Sighting) -> Result<String, String> {
        if sight.family == "hue-bridge" {
            let id = sight.id.clone();
            let bridge = id.trim_start_matches("hue-bridge:").to_string();
            self.note_hue_bridge(bridge, sight.ip, sight.name, sight.model, sight.fw_ver);
            return Ok(id);
        }
        if sight.family == "shelly" {
            let hub = self.clone();
            let fallback = sight.id.clone();
            tauri::async_runtime::spawn(async move {
                let port = if port == 0 { 80 } else { port };
                if let Ok(found) = drivers::shelly_devices(ip, port).await {
                    for item in found {
                        hub.observe(item);
                    }
                } else {
                    hub.observe(sight);
                }
            });
            return Ok(fallback);
        }
        if sight.family == "tasmota" {
            let hub = self.clone();
            let fallback = sight.id.clone();
            tauri::async_runtime::spawn(async move {
                let port = if port == 0 { 80 } else { port };
                if let Ok(found) = drivers::tasmota_devices(ip, port).await {
                    for item in found {
                        hub.observe(item);
                    }
                } else {
                    hub.observe(sight);
                }
            });
            return Ok(fallback);
        }
        let id = sight.id.clone();
        self.observe(sight);
        Ok(id)
    }

    /// Remember a host Hearth can see but not control. One entry per address.
    /// A later, more specific sight (a TV name, for example) replaces a bare host.
    pub fn note_presence(&self, sight: Sighting) {
        if sight.family != "network" {
            return;
        }
        let changed = {
            let mut inner = self.lock();
            if inner
                .devices
                .values()
                .any(|device| device.ip == sight.ip && device.family != "network")
            {
                return;
            }
            let id = format!("net:{}", sight.ip);
            let is_new = !inner.devices.contains_key(&id);
            let device = inner
                .devices
                .entry(id)
                .or_insert_with(|| blank_other(&sight));
            let was_offline = device.link == "offline";
            device.family = "network".into();
            device.support = vec!["presence".into()];
            device.power.clear();
            device.connected = false;
            device.link = "discovered".into();
            device.last_seen_ms = now_ms();
            if sight.port != 0 {
                device.port = sight.port;
            }
            let mut updated = is_new || was_offline;
            if kind_rank(&sight.kind) > kind_rank(&device.kind) {
                device.kind = sight.kind.clone();
                updated = true;
            }
            if !sight.name.is_empty()
                && sight.name != device.name
                && (device.name.is_empty() || kind_rank(&sight.kind) > kind_rank(&device.kind))
            {
                device.name = sight.name.clone();
                updated = true;
                eprintln!(
                    "hearth: {} is {}{}",
                    device.ip,
                    device.name,
                    if device.model.is_empty() {
                        String::new()
                    } else {
                        format!(", {}", device.model)
                    }
                );
            }
            if !sight.model.is_empty() && sight.model != device.model {
                device.model = sight.model.clone();
                updated = true;
            } else if !device.name.is_empty()
                && sight.model.is_empty()
                && (device.model.len() > 28 || device.model.contains("Limited") || device.model.contains('('))
            {
                device.model.clear();
                updated = true;
            }
            if is_new {
                eprintln!("hearth: saw {} {} at {}", device.kind, device.name, device.ip);
            }
            updated
        };
        if changed {
            self.emit_devices();
        }
    }

    pub fn note_neighbors(&self, sights: Vec<Sighting>) {
        if sights.is_empty() {
            return;
        }
        let mut changed = false;
        {
            let mut inner = self.lock();
            for sight in sights {
                if sight.family != "network" {
                    continue;
                }
                if inner
                    .devices
                    .values()
                    .any(|device| device.ip == sight.ip && device.family != "network")
                {
                    continue;
                }
                let id = format!("net:{}", sight.ip);
                let is_new = !inner.devices.contains_key(&id);
                let device = inner.devices.entry(id).or_insert_with(|| blank_other(&sight));
                let was_offline = device.link == "offline";
                device.family = "network".into();
                device.support = vec!["presence".into()];
                device.power.clear();
                device.connected = false;
                device.link = "discovered".into();
                device.last_seen_ms = now_ms();
                if is_new || was_offline {
                    changed = true;
                    if is_new {
                        eprintln!("hearth: saw {} at {}", device.kind, device.ip);
                    }
                }
                if device.kind.is_empty() || kind_rank(&device.kind) < kind_rank(&sight.kind) {
                    if device.kind != sight.kind {
                        device.kind = sight.kind;
                        changed = true;
                    }
                }
                if device.name.is_empty() && !sight.name.is_empty() {
                    device.name = sight.name;
                    changed = true;
                }
                if device.model.is_empty() && !sight.model.is_empty() {
                    device.model = sight.model;
                    changed = true;
                }
            }
        }
        if changed {
            self.emit_devices();
        }
    }

    pub fn observe(&self, sight: Sighting) {
        let is_new;
        {
            let mut inner = self.lock();
            let carried = if sight.family != "network" {
                inner.devices.remove(&format!("net:{}", sight.ip))
            } else {
                None
            };
            is_new = !inner.devices.contains_key(&sight.id);
            let device = inner
                .devices
                .entry(sight.id.clone())
                .or_insert_with(|| blank_other(&sight));
            device.ip = sight.ip.clone();
            device.port = sight.port;
            device.family = sight.family.clone();
            device.kind = sight.kind.clone();
            if !sight.model.is_empty() {
                device.model = sight.model.clone();
            }
            if !sight.fw_ver.is_empty() {
                device.fw_ver = sight.fw_ver.clone();
            }
            if !sight.name.is_empty() {
                device.name = sight.name.clone();
            } else if device.name.is_empty() {
                if let Some(old) = &carried {
                    if !old.name.is_empty() {
                        device.name = old.name.clone();
                    }
                }
            }
            if device.model.is_empty() {
                if let Some(old) = &carried {
                    if !old.model.is_empty() {
                        device.model = old.model.clone();
                    }
                }
            }
            if device.services.is_empty() {
                if let Some(old) = &carried {
                    if !old.services.is_empty() {
                        device.services = old.services.clone();
                        device.ports_checked = old.ports_checked;
                    }
                }
            }
            if !sight.support.is_empty() {
                device.support = sight.support.clone();
            }
            if !sight.power.is_empty() {
                device.power = sight.power.clone();
            }
            device.bright = sight.bright;
            device.color_mode = sight.color_mode;
            device.ct = sight.ct;
            device.rgb = sight.rgb;
            device.hue = sight.hue;
            device.sat = sight.sat;
            if !sight.reachable {
                device.connected = false;
                device.link = "offline".into();
            } else {
                device.last_seen_ms = now_ms();
                if sight.live {
                    device.connected = true;
                    device.link = "connected".into();
                } else if !device.connected {
                    device.link = "discovered".into();
                }
            }
        }
        if is_new {
            eprintln!(
                "hearth: found {} {} at {}",
                sight.family, sight.id, sight.ip
            );
        }
        self.emit_devices();
    }

    pub fn remove(&self, id: &str) {
        let removed = {
            let mut inner = self.lock();
            if let Some(session) = inner.sessions.remove(id) {
                let _ = session.cancel.send(true);
            }
            inner.devices.remove(id).is_some()
        };
        if removed {
            self.emit_devices();
        }
    }

    pub fn mark_quiet(&self, id: &str) {
        let changed = {
            let mut inner = self.lock();
            if let Some(device) = inner.devices.get_mut(id) {
                if device.connected {
                    device.connected = false;
                    device.link = "discovered".into();
                    true
                } else {
                    false
                }
            } else {
                false
            }
        };
        if changed {
            self.emit_devices();
        }
    }

    pub fn note_hue_bridge(&self, bridge_id: String, ip: String, name: String, model: String, fw: String) {
        if bridge_id.is_empty() {
            return;
        }
        self.touch_hue_ip(&bridge_id, &ip);
        let user = self.hue_user(&bridge_id);
        let hub = self.clone();
        tauri::async_runtime::spawn(async move {
            if let Some(user) = user {
                match drivers::hue_lights(&ip, &user, &bridge_id).await {
                    Ok(lights) => {
                        for light in lights {
                            hub.observe(light);
                        }
                        hub.remove(&format!("hue-bridge:{bridge_id}"));
                        return;
                    }
                    Err(err) => eprintln!("hearth: hue bridge {ip}: {err}"),
                }
            }
            hub.observe(drivers::hue_bridge_sighting(&bridge_id, &ip, &name, &model, &fw));
        });
    }

    pub fn send_command(&self, id: &str, method: &str, params: Value) -> Result<(), String> {
        if !ALLOWED.contains(&method) {
            return Err("That command is not supported.".into());
        }
        let device = {
            let inner = self.lock();
            inner
                .devices
                .get(id)
                .cloned()
                .ok_or_else(|| "That device is no longer in the list.".to_string())?
        };
        if device.family.is_empty() || device.family == "yeelight" {
            return self.send_yeelight(&device, method, params);
        }
        if matches!(device.family.as_str(), "bravia" | "androidtv" | "printer") {
            return self.send_media(&device, method, params);
        }
        if method != "pair"
            && !device.support.is_empty()
            && !device.support.iter().any(|item| item == method)
        {
            return Err("That device cannot do this.".into());
        }
        if method == "pair" {
            self.pair_hue(&device);
            return Ok(());
        }
        self.apply_optimistic(id, method, &params);
        self.emit_devices();
        let hub = self.clone();
        let method = method.to_string();
        let target = target_of(&device);
        let hue_user = drivers::hue_light_parts(&device.id).and_then(|(bridge, _)| self.hue_user(&bridge));
        let bridge_id = drivers::hue_light_parts(&device.id).map(|(bridge, _)| bridge);
        tauri::async_runtime::spawn(async move {
            let result = if target.family == "hue" {
                match (bridge_id, hue_user) {
                    (Some(bridge), Some(user)) => {
                        drivers::command_hue(&target, &method, &params, &bridge, &user).await
                    }
                    _ => Err("Pair the Hue bridge before controlling its lights.".into()),
                }
            } else {
                drivers::command(&target, &method, &params).await
            };
            match result {
                Ok(sight) => hub.observe(sight),
                Err(err) => hub.emit_error(&target.id, &err),
            }
        });
        Ok(())
    }

    fn send_yeelight(&self, device: &Device, method: &str, params: Value) -> Result<(), String> {
        let addr = format!("{}:{}", device.ip, device.port)
            .parse::<SocketAddr>()
            .map_err(|_| "The light has no usable address.".to_string())?;
        let id = device.id.as_str();
        self.ensure_session(id, addr);
        let tx = {
            let inner = self.lock();
            inner
                .sessions
                .get(id)
                .map(|session| session.tx.clone())
                .ok_or_else(|| "The connection to that light is still starting.".to_string())?
        };
        tx.send(Outbound {
            method: method.to_string(),
            params: params.clone(),
        })
        .map_err(|_| "Reconnecting to the light. Try again in a moment.".to_string())?;
        self.apply_optimistic(id, method, &params);
        self.emit_devices();
        Ok(())
    }

    fn pair_hue(&self, device: &Device) {
        let bridge_id = device
            .id
            .strip_prefix("hue-bridge:")
            .unwrap_or("")
            .to_string();
        if bridge_id.is_empty() {
            self.emit_error(&device.id, "This Hue bridge has no identifier.");
            return;
        }
        let ip = device.ip.clone();
        let device_id = device.id.clone();
        let hub = self.clone();
        tauri::async_runtime::spawn(async move {
            match drivers::hue_pair(&ip).await {
                Ok(username) => {
                    hub.save_hue(&bridge_id, &ip, &username);
                    match drivers::hue_lights(&ip, &username, &bridge_id).await {
                        Ok(lights) => {
                            for light in lights {
                                hub.observe(light);
                            }
                            hub.remove(&device_id);
                        }
                        Err(err) => hub.emit_error(&device_id, &err),
                    }
                }
                Err(err) => hub.emit_error(&device_id, &err),
            }
        });
    }

    pub fn sweep(&self) {
        let now = now_ms();
        let mut changed = false;
        {
            let mut inner = self.lock();
            for device in inner.devices.values_mut() {
                if device.connected {
                    continue;
                }
                let next = if now.saturating_sub(device.last_seen_ms) > OFFLINE_AFTER_MS {
                    "offline"
                } else {
                    "discovered"
                };
                if device.link != next {
                    device.link = next.to_string();
                    changed = true;
                }
            }
        }
        if changed {
            self.emit_devices();
        }
    }

    fn ensure_session(&self, id: &str, addr: SocketAddr) {
        let mut inner = self.lock();
        if let Some(session) = inner.sessions.get(id) {
            if session.addr == addr && !session.tx.is_closed() {
                return;
            }
        }
        if let Some(session) = inner.sessions.remove(id) {
            let _ = session.cancel.send(true);
        }
        self.spawn_session(&mut inner, id, addr);
    }

    fn restart_session(&self, id: &str, addr: SocketAddr) {
        let mut inner = self.lock();
        if let Some(session) = inner.sessions.remove(id) {
            let _ = session.cancel.send(true);
        }
        self.spawn_session(&mut inner, id, addr);
    }

    fn spawn_session(&self, inner: &mut Inner, id: &str, addr: SocketAddr) {
        let (tx, rx) = mpsc::unbounded_channel();
        let (cancel_tx, cancel_rx) = watch::channel(false);
        inner.sessions.insert(
            id.to_string(),
            SessionCtrl {
                tx,
                cancel: cancel_tx,
                addr,
            },
        );
        let hub = self.clone();
        let id = id.to_string();
        tauri::async_runtime::spawn(async move {
            session_loop(hub, id, addr, rx, cancel_rx).await;
        });
    }

    fn apply_optimistic(&self, id: &str, method: &str, params: &Value) {
        let mut inner = self.lock();
        let Some(device) = inner.devices.get_mut(id) else {
            return;
        };
        match method {
            "set_power" => {
                if let Some(power) = param_str(params, 0) {
                    device.power = power;
                }
            }
            "toggle" => {
                device.power = if device.power == "on" {
                    "off".into()
                } else {
                    "on".into()
                };
            }
            "set_bright" => {
                if let Some(bright) = param_u64(params, 0) {
                    device.bright = bright.clamp(1, 100) as u8;
                }
            }
            "set_rgb" => {
                if let Some(rgb) = param_u64(params, 0) {
                    device.rgb = rgb as u32;
                    device.color_mode = 1;
                }
            }
            "set_hsv" => {
                if let (Some(hue), Some(sat)) = (param_u64(params, 0), param_u64(params, 1)) {
                    device.hue = (hue % 360) as u16;
                    device.sat = sat.clamp(0, 100) as u8;
                    device.color_mode = 3;
                    let (r, g, b) = hsv_to_rgb(device.hue, device.sat, device.bright.max(1));
                    device.rgb = pack_rgb(r, g, b);
                }
            }
            "set_ct_abx" => {
                if let Some(ct) = param_u64(params, 0) {
                    device.ct = ct.clamp(1700, 6500) as u32;
                    device.color_mode = 2;
                }
            }
            "set_name" => {
                if let Some(name) = param_str(params, 0) {
                    device.name = name;
                }
            }
            _ => {}
        }
    }

    fn apply_props(&self, id: &str, params: &Value) {
        let Some(params) = params.as_object() else {
            return;
        };
        {
            let mut inner = self.lock();
            let Some(device) = inner.devices.get_mut(id) else {
                return;
            };
            if let Some(power) = params.get("power").and_then(json_string) {
                device.power = power.to_ascii_lowercase();
            }
            if let Some(bright) = params.get("bright").and_then(json_u64) {
                device.bright = bright.clamp(0, 100) as u8;
            }
            if let Some(ct) = params.get("ct").and_then(json_u64) {
                device.ct = ct as u32;
            }
            if let Some(rgb) = params.get("rgb").and_then(json_u64) {
                device.rgb = rgb as u32;
            }
            if let Some(hue) = params.get("hue").and_then(json_u64) {
                device.hue = (hue % 360) as u16;
            }
            if let Some(sat) = params.get("sat").and_then(json_u64) {
                device.sat = sat.clamp(0, 100) as u8;
            }
            if let Some(mode) = params.get("color_mode").and_then(json_u64) {
                device.color_mode = mode.min(3) as u8;
            }
            if let Some(name) = params.get("name").and_then(json_string) {
                let name = decode_name(&name);
                if !name.is_empty() {
                    device.name = name;
                }
            }
            device.connected = true;
            device.link = "connected".into();
            device.last_seen_ms = now_ms();
        }
        self.emit_devices();
    }

    fn apply_get_prop(&self, id: &str, result: &[Value]) {
        let read = |index: usize| result.get(index).and_then(json_string);
        {
            let mut inner = self.lock();
            let Some(device) = inner.devices.get_mut(id) else {
                return;
            };
            if let Some(power) = read(0) {
                device.power = power.to_ascii_lowercase();
            }
            if let Some(bright) = read(1).and_then(|v| v.parse::<u64>().ok()) {
                device.bright = bright.clamp(0, 100) as u8;
            }
            if let Some(ct) = read(2).and_then(|v| v.parse::<u32>().ok()) {
                device.ct = ct;
            }
            if let Some(rgb) = read(3).and_then(|v| v.parse::<u32>().ok()) {
                device.rgb = rgb;
            }
            if let Some(hue) = read(4).and_then(|v| v.parse::<u16>().ok()) {
                device.hue = hue % 360;
            }
            if let Some(sat) = read(5).and_then(|v| v.parse::<u64>().ok()) {
                device.sat = sat.clamp(0, 100) as u8;
            }
            if let Some(mode) = read(6).and_then(|v| v.parse::<u8>().ok()) {
                device.color_mode = mode;
            }
            if let Some(name) = read(7) {
                let name = decode_name(&name);
                if !name.is_empty() {
                    device.name = name;
                }
            }
            device.connected = true;
            device.link = "connected".into();
            device.last_seen_ms = now_ms();
        }
        self.emit_devices();
    }

    fn handle_line(&self, id: &str, line: &str) {
        let line = line.trim();
        if line.is_empty() {
            return;
        }
        let value: Value = match serde_json::from_str(line) {
            Ok(value) => value,
            Err(_) => return,
        };
        if let Some(error) = value.get("error") {
            let message = error
                .get("message")
                .and_then(|item| item.as_str())
                .unwrap_or("The light rejected a command");
            self.emit_error(id, message);
            return;
        }
        if value.get("method").and_then(|item| item.as_str()) == Some("props") {
            if let Some(params) = value.get("params") {
                self.apply_props(id, params);
            }
            return;
        }
        if value.get("id").and_then(|item| item.as_u64()) == Some(1) {
            if let Some(result) = value.get("result").and_then(|item| item.as_array()) {
                self.apply_get_prop(id, result);
            }
        }
    }

    fn set_connected(&self, id: &str, connected: bool) {
        let now = now_ms();
        {
            let mut inner = self.lock();
            let Some(device) = inner.devices.get_mut(id) else {
                return;
            };
            device.connected = connected;
            if connected {
                device.link = "connected".into();
                device.last_seen_ms = now;
            } else if now.saturating_sub(device.last_seen_ms) > OFFLINE_AFTER_MS {
                device.link = "offline".into();
            } else {
                device.link = "discovered".into();
            }
        }
        self.emit_devices();
    }

    fn emit_devices(&self) {
        let devices = self.snapshot();
        crate::mcp::publish(&devices);
        self.app.emit("devices", &devices).ok();
        if let Some(tray) = self.app.try_state::<crate::tray::Tray>() {
            tray.sync(&devices);
        }
    }

    fn send_media(&self, device: &Device, method: &str, params: Value) -> Result<(), String> {
        if device.family == "printer" {
            return Err("Hearth can read this printer. It does not print or pause jobs.".into());
        }
        if method == "pair" {
            let pin = param_str(&params, 0).unwrap_or_default();
            if device.family == "bravia" {
                self.pair_bravia(device, &pin);
            } else {
                self.pair_android(device, &pin);
            }
            return Ok(());
        }
        if device.family == "bravia" {
            let cookie = self
                .bravia_cookie(&device.id)
                .ok_or_else(|| "Pair this TV first. Turn it on, then enter the PIN it shows.".to_string())?;
            self.apply_optimistic(&device.id, method, &params);
            self.emit_devices();
            let hub = self.clone();
            let id = device.id.clone();
            let ip = device.ip.clone();
            let bright = device.bright;
            let method = method.to_string();
            tauri::async_runtime::spawn(async move {
                let Ok(addr) = ip.parse() else {
                    hub.emit_error(&id, "That TV has no usable address.");
                    return;
                };
                match crate::media::bravia_command(addr, &id, &cookie, &method, &params, bright).await {
                    Ok(sight) => hub.observe(sight),
                    Err(err) => hub.emit_error(&id, &err),
                }
            });
            return Ok(());
        }
        let tx = self
            .atv_cmds
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .get(&device.id)
            .cloned()
            .ok_or_else(|| "Still connecting to the TV.".to_string())?;
        let command = match method {
            "set_power" => AtvCommand::Power(param_str(&params, 0).unwrap_or_default() != "off"),
            "volume_up" => AtvCommand::Key("volume_up".into()),
            "volume_down" => AtvCommand::Key("volume_down".into()),
            "mute" => AtvCommand::Key("mute".into()),
            "key" => AtvCommand::Key(param_str(&params, 0).unwrap_or_default()),
            _ => return Err("That command is not supported.".into()),
        };
        tx.send(command)
            .map_err(|_| "The TV connection dropped. It will reconnect.".to_string())?;
        self.apply_optimistic(&device.id, method, &params);
        self.emit_devices();
        Ok(())
    }

    fn pair_bravia(&self, device: &Device, pin: &str) {
        let hub = self.clone();
        let id = device.id.clone();
        let ip = device.ip.clone();
        let pin = pin.to_string();
        let bright = device.bright;
        tauri::async_runtime::spawn(async move {
            let Ok(addr) = ip.parse() else {
                hub.emit_error(&id, "That TV has no usable address.");
                return;
            };
            let pin = if pin.trim().is_empty() { None } else { Some(pin.as_str()) };
            match crate::media::bravia_register(addr, pin).await {
                Ok(crate::media::BraviaPair::NeedPin) => {
                    hub.emit_error(&id, "Enter the 4-digit PIN shown on the TV.");
                }
                Ok(crate::media::BraviaPair::Cookie(cookie)) => {
                    hub.save_bravia(&id, &cookie);
                    match crate::media::bravia_state(addr, &id, Some(&cookie), bright).await {
                        Ok(sight) => hub.observe(sight),
                        Err(err) => hub.emit_error(&id, &err),
                    }
                }
                Err(err) => hub.emit_error(&id, &err),
            }
        });
    }

    fn pair_android(&self, device: &Device, pin: &str) {
        let pin = pin.trim().to_string();
        if !pin.is_empty() {
            let sent = self
                .atv_pins
                .lock()
                .unwrap_or_else(|err| err.into_inner())
                .get(&device.id)
                .and_then(|tx| tx.send(pin).ok())
                .is_some();
            if !sent {
                self.emit_error(&device.id, "Show the code on the TV first.");
            }
            return;
        }
        if self
            .atv_pins
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .contains_key(&device.id)
        {
            self.emit_error(&device.id, "A code should already be on the TV screen.");
            return;
        }
        let identity = match self.android_identity(&device.id) {
            Some(identity) => identity,
            None => {
                self.emit_error(&device.id, "Could not create a certificate for this TV.");
                return;
            }
        };
        let (tx, rx) = mpsc::unbounded_channel();
        self.atv_pins
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .insert(device.id.clone(), tx);
        let hub = self.clone();
        let id = device.id.clone();
        let ip = device.ip.clone();
        tauri::async_runtime::spawn(async move {
            let result = atv::pair(&ip, &identity, rx).await;
            hub.atv_pins
                .lock()
                .unwrap_or_else(|err| err.into_inner())
                .remove(&id);
            match result {
                Ok(()) => {
                    hub.mark_android_paired(&id);
                    if let Ok(addr) = ip.parse::<std::net::Ipv4Addr>() {
                        let (name, model, _) = crate::media::describe_screen(addr).await.unwrap_or_default();
                        let mut sight = blank_screen(&id, &ip, "androidtv", &crate::media::android_support(true));
                        sight.name = name;
                        sight.model = model;
                        sight.live = true;
                        hub.observe(sight);
                    }
                    hub.spawn_android(&id, &ip);
                }
                Err(err) => hub.emit_error(&id, &err),
            }
        });
        self.emit_error(&device.id, "Enter the hex code shown on the TV.");
    }

    pub fn poll_media(&self) {
        self.spawn_android_sessions();
        for device in self.snapshot() {
            if device.family != "bravia" && device.family != "printer" {
                continue;
            }
            let hub = self.clone();
            tauri::async_runtime::spawn(async move {
                let Ok(ip) = device.ip.parse() else {
                    return;
                };
                let result = if device.family == "printer" {
                    crate::media::printer_state(ip, &device.id).await
                } else {
                    crate::media::bravia_state(ip, &device.id, hub.bravia_cookie(&device.id).as_deref(), device.bright).await
                };
                if let Ok(sight) = result {
                    hub.observe(sight);
                }
            });
        }
    }

    fn consider_protocols(&self, ip: &str, services: &[String]) {
        let family = self
            .snapshot()
            .into_iter()
            .find(|device| device.ip == ip)
            .map(|device| device.family);
        let printable = services.iter().any(|service| service.starts_with("631/"));
        let screen = services.iter().any(|service| service.contains("8008/") || service.contains("8009/"));
        if !printable && !screen {
            return;
        }
        if matches!(
            family.as_deref(),
            Some("yeelight" | "kasa" | "shelly" | "wemo" | "wled" | "tasmota" | "wiz" | "govee" | "hue" | "hue-bridge")
        ) {
            return;
        }
        let hub = self.clone();
        let ip_text = ip.to_string();
        let already_printer = family.as_deref() == Some("printer");
        let already_screen = matches!(family.as_deref(), Some("bravia" | "androidtv"));
        tauri::async_runtime::spawn(async move {
            let Ok(addr) = ip_text.parse::<std::net::Ipv4Addr>() else {
                return;
            };
            if printable && !already_printer && !already_screen {
                if let Ok(sight) = crate::media::printer_state(addr, &format!("ipp:{ip_text}")).await {
                    hub.observe(sight);
                }
            }
            if screen && !already_screen {
                let (name, model, manufacturer) = crate::media::describe_screen(addr).await.unwrap_or_default();
                let bravia = crate::media::is_bravia(&model, &manufacturer);
                if bravia || manufacturer.is_empty() {
                    let id = format!("bravia:{ip_text}");
                    let cookie = hub.bravia_cookie(&id);
                    if let Ok(mut sight) = crate::media::bravia_state(addr, &id, cookie.as_deref(), 0).await {
                        if bravia || manufacturer.is_empty() {
                            sight.name = name;
                            sight.model = model;
                            hub.observe(sight);
                            return;
                        }
                    }
                }
                if crate::media::port_open(addr, 6466).await {
                    let id = format!("atv:{ip_text}");
                    let paired = hub.android_identity_saved(&id);
                    let mut sight = blank_screen(&id, &ip_text, "androidtv", &crate::media::android_support(paired));
                    sight.name = name;
                    sight.model = model;
                    sight.live = paired;
                    hub.observe(sight);
                    if paired {
                        hub.spawn_android(&id, &ip_text);
                    }
                }
            }
        });
    }

    fn spawn_android_sessions(&self) {
        for device in self.snapshot() {
            if device.family == "androidtv" && self.android_identity_saved(&device.id) {
                self.spawn_android(&device.id, &device.ip);
            }
        }
    }

    fn spawn_android(&self, id: &str, ip: &str) {
        let mut cmds = self.atv_cmds.lock().unwrap_or_else(|err| err.into_inner());
        if cmds.contains_key(id) {
            return;
        }
        let Some(identity) = self.load_android(id) else {
            return;
        };
        let (tx, rx) = mpsc::unbounded_channel();
        cmds.insert(id.to_string(), tx);
        drop(cmds);
        let hub = self.clone();
        let id = id.to_string();
        let ip = ip.to_string();
        tauri::async_runtime::spawn(async move {
            atv::run(&ip, identity, rx, move |state| hub.apply_atv(&id, state)).await;
        });
    }

    fn apply_atv(&self, id: &str, state: AtvState) {
        let changed = {
            let mut inner = self.lock();
            let Some(device) = inner.devices.get_mut(id) else {
                return;
            };
            match state {
                AtvState::Power(on) => {
                    let power = if on { "on" } else { "off" };
                    if device.power != power {
                        device.power = power.into();
                        device.link = "connected".into();
                        device.connected = true;
                        device.last_seen_ms = now_ms();
                        true
                    } else {
                        false
                    }
                }
                AtvState::Volume { level } => {
                    if device.bright != level {
                        device.bright = level;
                        true
                    } else {
                        false
                    }
                }
            }
        };
        if changed {
            self.emit_devices();
        }
    }

    fn emit_error(&self, id: &str, message: &str) {
        self.app
            .emit(
                "command-error",
                serde_json::json!({ "deviceId": id, "message": message }),
            )
            .ok();
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|err| err.into_inner())
    }
}

async fn session_loop(
    hub: Hub,
    id: String,
    addr: SocketAddr,
    mut rx: mpsc::UnboundedReceiver<Outbound>,
    mut cancel_rx: watch::Receiver<bool>,
) {
    let mut backoff = 1u64;
    loop {
        if *cancel_rx.borrow() {
            break;
        }
        let connect = tokio::time::timeout(Duration::from_secs(4), TcpStream::connect(addr));
        tokio::select! {
            changed = cancel_rx.changed() => {
                if changed.is_err() || *cancel_rx.borrow() {
                    break;
                }
            }
            result = connect => {
                match result {
                    Ok(Ok(stream)) => {
                        backoff = 1;
                        hub.set_connected(&id, true);
                        let end = drive_connection(&hub, &id, stream, &mut rx, &mut cancel_rx).await;
                        hub.set_connected(&id, false);
                        if end == SessionEnd::Cancelled {
                            break;
                        }
                    }
                    _ => {
                        hub.set_connected(&id, false);
                    }
                }
            }
        }
        if *cancel_rx.borrow() {
            break;
        }
        tokio::select! {
            changed = cancel_rx.changed() => {
                if changed.is_err() || *cancel_rx.borrow() {
                    break;
                }
            }
            _ = tokio::time::sleep(Duration::from_secs(backoff)) => {}
        }
        backoff = (backoff * 2).min(8);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SessionEnd {
    Disconnected,
    Cancelled,
}

async fn drive_connection(
    hub: &Hub,
    id: &str,
    stream: TcpStream,
    rx: &mut mpsc::UnboundedReceiver<Outbound>,
    cancel_rx: &mut watch::Receiver<bool>,
) -> SessionEnd {
    let _ = stream.set_nodelay(true);
    let (read, mut write) = stream.into_split();
    let mut lines = BufReader::new(read).lines();
    if write.write_all(GET_PROP.as_bytes()).await.is_err() {
        return SessionEnd::Disconnected;
    }
    let mut next_id = 10u64;
    loop {
        tokio::select! {
            changed = cancel_rx.changed() => {
                if changed.is_err() || *cancel_rx.borrow() {
                    return SessionEnd::Cancelled;
                }
            }
            line = lines.next_line() => {
                match line {
                    Ok(Some(line)) => hub.handle_line(id, &line),
                    _ => return SessionEnd::Disconnected,
                }
            }
            incoming = rx.recv() => {
                match incoming {
                    Some(command) => {
                        let payload = serde_json::json!({
                            "id": next_id,
                            "method": command.method,
                            "params": command.params,
                        });
                        next_id += 1;
                        let mut text = payload.to_string();
                        text.push_str("\r\n");
                        if write.write_all(text.as_bytes()).await.is_err() {
                            hub.emit_error(id, "The light closed the connection.");
                            return SessionEnd::Disconnected;
                        }
                    }
                    None => return SessionEnd::Cancelled,
                }
            }
        }
    }
}

fn blank_device(id: &str, ip: &str, port: u16) -> Device {
    Device {
        id: id.to_string(),
        ip: ip.to_string(),
        port,
        model: String::new(),
        family: "yeelight".into(),
        kind: "light".into(),
        fw_ver: String::new(),
        support: Vec::new(),
        power: "off".into(),
        bright: 100,
        color_mode: 2,
        ct: 4000,
        rgb: 0x00FF_FFFF,
        hue: 180,
        sat: 0,
        name: String::new(),
        connected: false,
        link: "discovered".into(),
        last_seen_ms: now_ms(),
        ports_checked: false,
        services: Vec::new(),
    }
}

fn apply_ad(device: &mut Device, ad: &Advertisement) {
    device.ip = ad.ip.clone();
    device.port = ad.port;
    if !ad.model.is_empty() {
        device.model = ad.model.clone();
    }
    if !ad.fw_ver.is_empty() {
        device.fw_ver = ad.fw_ver.clone();
    }
    if !ad.support.is_empty() {
        device.support = ad.support.clone();
    }
    if let Some(power) = &ad.power {
        device.power = power.clone();
    }
    if let Some(bright) = ad.bright {
        device.bright = bright;
    }
    if let Some(mode) = ad.color_mode {
        device.color_mode = mode;
    }
    if let Some(ct) = ad.ct {
        device.ct = ct;
    }
    if let Some(rgb) = ad.rgb {
        device.rgb = rgb;
    }
    if let Some(hue) = ad.hue {
        device.hue = hue;
    }
    if let Some(sat) = ad.sat {
        device.sat = sat;
    }
    if let Some(name) = &ad.name {
        if !name.is_empty() {
            device.name = name.clone();
        }
    }
    device.last_seen_ms = now_ms();
    if !device.connected {
        device.link = "discovered".into();
    }
}

fn param_str(params: &Value, index: usize) -> Option<String> {
    let value = params.as_array()?.get(index)?;
    json_string(value)
}

fn param_u64(params: &Value, index: usize) -> Option<u64> {
    let value = params.as_array()?.get(index)?;
    json_u64(value)
}

fn json_string(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

fn json_u64(value: &Value) -> Option<u64> {
    match value {
        Value::Number(number) => number.as_u64().or_else(|| number.as_f64().map(|n| n as u64)),
        Value::String(text) => text.parse().ok(),
        _ => None,
    }
}

fn kind_rank(kind: &str) -> u8 {
    match kind {
        "phone" => 6,
        "tv" | "printer" => 5,
        "speaker" => 4,
        "computer" | "router" => 3,
        "device" => 1,
        _ => 0,
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn blank_screen(id: &str, ip: &str, family: &str, support: &[String]) -> Sighting {
    Sighting {
        id: id.to_string(),
        ip: ip.to_string(),
        port: if family == "androidtv" { 6466 } else { 80 },
        family: family.to_string(),
        kind: "tv".into(),
        model: String::new(),
        fw_ver: String::new(),
        name: String::new(),
        support: support.to_vec(),
        power: String::new(),
        bright: 0,
        color_mode: 0,
        ct: 0,
        rgb: 0,
        hue: 0,
        sat: 0,
        live: false,
        reachable: true,
    }
}

fn blank_other(sight: &Sighting) -> Device {
    Device {
        id: sight.id.clone(),
        ip: sight.ip.clone(),
        port: sight.port,
        model: sight.model.clone(),
        family: sight.family.clone(),
        kind: sight.kind.clone(),
        fw_ver: sight.fw_ver.clone(),
        support: sight.support.clone(),
        power: if sight.power.is_empty() {
            "off".into()
        } else {
            sight.power.clone()
        },
        bright: sight.bright,
        color_mode: sight.color_mode,
        ct: sight.ct,
        rgb: sight.rgb,
        hue: sight.hue,
        sat: sight.sat,
        name: sight.name.clone(),
        connected: false,
        link: "discovered".into(),
        last_seen_ms: now_ms(),
        ports_checked: false,
        services: Vec::new(),
    }
}

fn is_lan_ip(ip: &str) -> bool {
    let Ok(ip) = ip.parse::<Ipv4Addr>() else {
        return false;
    };
    let [a, b, _, _] = ip.octets();
    a == 10 || (a == 172 && (16..=31).contains(&b)) || (a == 192 && b == 168)
}

fn target_of(device: &Device) -> Target {
    Target {
        id: device.id.clone(),
        ip: device.ip.clone(),
        port: device.port,
        family: device.family.clone(),
        kind: device.kind.clone(),
        support: device.support.clone(),
        bright: device.bright,
        ct: device.ct,
        rgb: device.rgb,
    }
}

impl Hub {
    fn secrets(&self) -> Secrets {
        self.secrets
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clone()
    }

    fn touch_hue_ip(&self, bridge_id: &str, ip: &str) {
        let snapshot = {
            let mut secrets = self.secrets.lock().unwrap_or_else(|err| err.into_inner());
            match secrets.hue.get_mut(bridge_id) {
                Some(cred) if cred.ip != ip => cred.ip = ip.to_string(),
                _ => return,
            }
            secrets.clone()
        };
        write_secrets(&self.secrets_path, &snapshot);
    }

    fn bravia_cookie(&self, id: &str) -> Option<String> {
        let cookie = self.secrets().bravia.get(id)?.cookie.clone();
        if cookie.is_empty() { None } else { Some(cookie) }
    }

    fn save_bravia(&self, id: &str, cookie: &str) {
        let mut secrets = self.secrets.lock().unwrap_or_else(|err| err.into_inner());
        secrets.bravia.insert(id.to_string(), BraviaCred { cookie: cookie.to_string() });
        write_secrets(&self.secrets_path, &secrets);
    }

    fn android_identity_saved(&self, id: &str) -> bool {
        self.secrets().androidtv.get(id).is_some_and(|cred| cred.paired)
    }

    fn load_android(&self, id: &str) -> Option<AtvIdentity> {
        let cred = self.secrets().androidtv.get(id)?.clone();
        let cert = STANDARD.decode(cred.cert).ok()?;
        let key = STANDARD.decode(cred.key).ok()?;
        Some(AtvIdentity { cert, key })
    }

    fn android_identity(&self, id: &str) -> Option<AtvIdentity> {
        if let Some(identity) = self.load_android(id) {
            return Some(identity);
        }
        let identity = atv::generate().ok()?;
        let mut secrets = self.secrets.lock().unwrap_or_else(|err| err.into_inner());
        secrets.androidtv.insert(
            id.to_string(),
            AtvCred {
                cert: STANDARD.encode(&identity.cert),
                key: STANDARD.encode(&identity.key),
                paired: false,
            },
        );
        write_secrets(&self.secrets_path, &secrets);
        Some(identity)
    }

    fn mark_android_paired(&self, id: &str) {
        let mut secrets = self.secrets.lock().unwrap_or_else(|err| err.into_inner());
        if let Some(cred) = secrets.androidtv.get_mut(id) {
            cred.paired = true;
        }
        write_secrets(&self.secrets_path, &secrets);
    }

    fn save_hue(&self, bridge_id: &str, ip: &str, username: &str) {
        let mut secrets = self.secrets.lock().unwrap_or_else(|err| err.into_inner());
        secrets.hue.insert(
            bridge_id.to_string(),
            HueCred {
                ip: ip.to_string(),
                username: username.to_string(),
            },
        );
        write_secrets(&self.secrets_path, &secrets);
    }
}

fn secrets_path(app: &AppHandle) -> PathBuf {
    let dir = app.path().app_config_dir().unwrap_or_else(|_| {
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
        PathBuf::from(home).join(".config/hearth")
    });
    dir.join("bridges.json")
}

fn load_secrets(path: &PathBuf) -> Secrets {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Secrets::default();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

fn write_secrets(path: &PathBuf, secrets: &Secrets) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(text) = serde_json::to_string_pretty(secrets) {
        let _ = std::fs::write(path, text);
    }
}
