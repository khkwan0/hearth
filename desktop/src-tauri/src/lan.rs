//! Finds Kasa, Shelly, Wemo, WLED, Tasmota, WiZ, Govee, and Hue devices on the LAN.

use crate::drivers::{self, Target};
use crate::hub::Hub;
use if_addrs::{get_if_addrs, IfAddr};
use socket2::{Domain, Protocol, Socket, Type};
use std::collections::HashSet;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::{TcpStream, UdpSocket};
use tokio::sync::{broadcast, Semaphore};

const SSDP: Ipv4Addr = Ipv4Addr::new(239, 255, 255, 250);
const MDNS: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);

const SSDP_SEARCH: &[u8] = b"M-SEARCH * HTTP/1.1\r\n\
HOST: 239.255.255.250:1900\r\n\
MAN: \"ssdp:discover\"\r\n\
MX: 2\r\n\
ST: ssdp:all\r\n\r\n";

const QUERIES: &[&str] = &[
    "_shelly._tcp.local",
    "_wled._tcp.local",
    "_hue._tcp.local",
    "_tasmota._tcp.local",
    "_http._tcp.local",
    "_googlecast._tcp.local",
    "_androidtvremote2._tcp.local",
    "_dial._tcp.local",
    "_airplay._tcp.local",
    "_raop._tcp.local",
    "_ipp._tcp.local",
    "_ipps._tcp.local",
    "_printer._tcp.local",
    "_companion-link._tcp.local",
    "_apple-mobdev2._tcp.local",
    "_device-info._tcp.local",
    "_smb._tcp.local",
    "_workstation._tcp.local",
    "_spotify-connect._tcp.local",
    "_sonos._tcp.local",
];

struct Gate {
    inflight: Mutex<HashSet<String>>,
}

impl Gate {
    fn enter(&self, key: &str) -> bool {
        self.inflight
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .insert(key.to_string())
    }

    fn leave(&self, key: &str) {
        self.inflight
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .remove(key);
    }
}

pub async fn run(hub: Hub, mut scan_rx: broadcast::Receiver<()>) {
    let gate = Arc::new(Gate {
        inflight: Mutex::new(HashSet::new()),
    });
    let socket = match open_socket(0) {
        Ok(socket) => socket,
        Err(err) => {
            eprintln!("hearth: LAN discovery socket failed: {err}");
            return;
        }
    };
    if let Ok(mdns) = open_socket(5353) {
        let hub = hub.clone();
        let gate = gate.clone();
        tauri::async_runtime::spawn(async move {
            listen(hub, gate, mdns).await;
        });
    }
    let mut interval = tokio::time::interval(Duration::from_secs(12));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut buf = [0u8; 8192];
    loop {
        tokio::select! {
            _ = scan_rx.recv() => {
                search(&socket).await;
                refresh_known(&hub, &gate);
                probe_neighbors(&socket, &hub).await;
            }
            _ = interval.tick() => {
                search(&socket).await;
                refresh_known(&hub, &gate);
                probe_neighbors(&socket, &hub).await;
            }
            received = socket.recv_from(&mut buf) => {
                match received {
                    Ok((size, from)) => dispatch(&hub, &gate, &buf[..size], from),
                    Err(err) => eprintln!("hearth: LAN discovery read failed: {err}"),
                }
            }
        }
    }
}

async fn listen(hub: Hub, gate: Arc<Gate>, socket: UdpSocket) {
    let mut buf = [0u8; 8192];
    loop {
        match socket.recv_from(&mut buf).await {
            Ok((size, from)) => dispatch(&hub, &gate, &buf[..size], from),
            Err(err) => {
                eprintln!("hearth: LAN discovery read failed: {err}");
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
    }
}

fn dispatch(hub: &Hub, gate: &Arc<Gate>, packet: &[u8], from: SocketAddr) {
    if packet.starts_with(b"HTTP/1.") || packet.starts_with(b"NOTIFY") {
        handle_ssdp(hub, gate, packet, from);
        return;
    }
    if packet.first() == Some(&b'{') {
        handle_json(hub, gate, packet, from);
        return;
    }
    if let Some(sight) = from.ip().to_string().parse::<Ipv4Addr>().ok().and_then(|ip| drivers::kasa_from_datagram(ip, packet))
    {
        hub.observe(sight);
        return;
    }
    let source = match from.ip() {
        std::net::IpAddr::V4(ip) => Some(ip),
        _ => None,
    };
    for mut hit in drivers::mdns_services(packet) {
        if hit.ip.is_none() {
            hit.ip = source;
        }
        handle_service(hub, gate, hit);
    }
    if let Some(ip) = source {
        if let Some(name) = drivers::mdns_hostname(packet) {
            let kind = if name.to_ascii_lowercase().contains("iphone") || name.to_ascii_lowercase().contains("ipad") {
                "phone"
            } else {
                "device"
            };
            hub.note_presence(drivers::presence_sight(ip, 0, kind, &name, ""));
        }
    }
    schedule_port_scans(hub);
}

fn handle_json(hub: &Hub, gate: &Arc<Gate>, packet: &[u8], from: SocketAddr) {
    let Ok(ip) = from_v4(from) else {
        return;
    };
    if let Ok(value) = serde_json::from_slice::<serde_json::Value>(packet) {
        let method = value.get("method").and_then(|item| item.as_str()).unwrap_or("");
        if method == "registration" || method == "getPilot" {
            adopt(hub, gate, format!("wiz:{ip}"), move |hub| async move {
                if let Ok(sight) = drivers::refresh(&wiz_target(&ip.to_string()), None).await {
                    hub.observe(sight);
                }
            });
            return;
        }
    }
    if let Some((ip, mac, sku)) = drivers::govee_scan_sight(ip, packet) {
        let sku2 = sku.clone();
        adopt(hub, gate, format!("govee:{mac}"), move |hub| async move {
            match drivers::govee_with_identity(ip, &mac, &sku2).await {
                Ok(sight) => hub.observe(sight),
                Err(err) => eprintln!("hearth: govee {ip} did not report status: {err}"),
            }
        });
    }
}

fn wiz_target(ip: &str) -> Target {
    Target {
        id: format!("wiz:{ip}"),
        ip: ip.to_string(),
        port: 38899,
        family: "wiz".into(),
        kind: "light".into(),
        support: Vec::new(),
        bright: 100,
        ct: 4000,
        rgb: 0,
    }
}

fn handle_ssdp(hub: &Hub, gate: &Arc<Gate>, packet: &[u8], from: SocketAddr) {
    let text = String::from_utf8_lossy(packet);
    let headers = drivers::parse_ssdp(&text);
    let blob = format!(
        "{} {}",
        headers.get("server").map(String::as_str).unwrap_or(""),
        headers.get("st").map(String::as_str).unwrap_or("")
    )
    .to_ascii_lowercase();
    if blob.contains("yeelight") || blob.contains("wifi_bulb") {
        return;
    }
    let source = from_v4(from).ok();
    if let Some(bridge) = headers.get("hue-bridgeid").cloned().or_else(|| {
        if blob.contains("ipbridge") || blob.contains("hue") && blob.contains("bridge") {
            headers.get("hue-bridgeid").cloned()
        } else {
            None
        }
    }) {
        let ip = location_ip(headers.get("location"), source);
        if let Some(ip) = ip {
            note_hue(hub, gate, bridge, ip);
        }
        return;
    }
    if blob.contains("philips") && blob.contains("hue") {
        if let Some(ip) = location_ip(headers.get("location"), source) {
            let hub = hub.clone();
            let gate = gate.clone();
            tauri::async_runtime::spawn(async move {
                if let Ok(info) = drivers::hue_describe(&ip).await {
                    note_hue(&hub, &gate, info.bridge_id, ip);
                }
            });
        }
        return;
    }
    let st = headers.get("st").map(String::as_str).unwrap_or("").to_ascii_lowercase();
    let server = headers.get("server").map(String::as_str).unwrap_or("").to_ascii_lowercase();
    let usn = headers.get("usn").map(|value| value.to_ascii_lowercase()).unwrap_or_default();
    if st.contains("belkin") || server.contains("belkin") || usn.contains("belkin") {
        let Some(location) = headers.get("location") else {
            return;
        };
        let Some((ip, port)) = drivers::host_port_from_url(location) else {
            return;
        };
        if !st.contains("controllee")
            && !st.contains("insight")
            && !st.contains("lightswitch")
            && !usn.contains("controllee")
            && !usn.contains("insight")
            && !usn.contains("lightswitch")
        {
            return;
        }
        let serial = wemo_serial(headers.get("usn").map(String::as_str).unwrap_or(&ip));
        let Ok(addr) = ip.parse::<Ipv4Addr>() else {
            return;
        };
        adopt(hub, gate, format!("wemo:{serial}"), move |hub| async move {
            if let Ok(sight) = drivers::wemo_describe(addr, port, &serial).await {
                hub.observe(sight);
            }
        });
        return;
    }
        if server.contains("shelly") {
        if let Some(ip) = location_ip(headers.get("location"), source) {
            let Ok(addr) = ip.parse::<Ipv4Addr>() else {
                return;
            };
            adopt_shelly(hub, gate, addr, 80, String::new());
        }
        return;
    }
    if let Some(found) = drivers::presence_from_ssdp(&headers, source) {
        let location = headers.get("location").cloned().unwrap_or_default();
        let ip = found.ip.clone();
        adopt(hub, gate, format!("upnp:{ip}"), move |hub| async move {
            let mut found = found;
            if !location.is_empty() {
                if let Some((name, model)) = drivers::upnp_identity(&location).await {
                    if !name.is_empty() {
                        found.name = name;
                    }
                    if !model.is_empty() {
                        found.model = model;
                    }
                }
            }
            hub.note_presence(found);
        });
    }
}

fn note_hue(hub: &Hub, gate: &Arc<Gate>, bridge_id: String, ip: String) {
    adopt(hub, gate, format!("hue:{bridge_id}"), move |hub| async move {
        let described = drivers::hue_describe(&ip).await.ok();
        let id = described
            .as_ref()
            .map(|info| info.bridge_id.clone())
            .unwrap_or(bridge_id);
        let name = described
            .as_ref()
            .map(|info| info.name.clone())
            .unwrap_or_else(|| "Hue".into());
        let model = described
            .as_ref()
            .map(|info| info.model.clone())
            .unwrap_or_default();
        let fw = described.as_ref().map(|info| info.fw.clone()).unwrap_or_default();
        hub.note_hue_bridge(id, ip, name, model, fw);
    });
}

fn handle_service(hub: &Hub, gate: &Arc<Gate>, hit: drivers::ServiceHit) {
    let Some(ip) = hit.ip else {
        return;
    };
    let service = hit.service.to_ascii_lowercase();
    let instance = hit.instance.to_ascii_lowercase();
    let txt = hit.txt.join(" ").to_ascii_lowercase();
    let label = drivers::instance_label(&hit.instance);
    if service.contains("_shelly._tcp") {
        adopt_shelly(hub, gate, ip, hit.port, label);
    } else if service.contains("_wled._tcp") {
        adopt(hub, gate, format!("wled:{ip}"), move |hub| async move {
            if let Ok(mut sight) = drivers::refresh(&http_target(&ip.to_string(), hit.port, "wled"), None).await {
                if sight.name.is_empty() {
                    sight.name = label;
                }
                hub.observe(sight);
            }
        });
    } else if service.contains("_hue._tcp") || service.contains("_hue") {
        note_hue(hub, gate, String::new(), ip.to_string());
    } else if service.contains("tasmota")
        || instance.contains("tasmota")
        || txt.contains("tasmota")
    {
        let port = hit.port;
        adopt(hub, gate, format!("tasmota:{ip}"), move |hub| async move {
            if let Ok(found) = drivers::tasmota_devices(ip, port).await {
                for sight in found {
                    hub.observe(sight);
                }
            }
        });
    } else if let Some(found) = drivers::presence_from_mdns(&hit) {
        hub.note_presence(found);
    }
}

fn http_target(ip: &str, port: u16, family: &str) -> Target {
    Target {
        id: format!("{family}:{ip}"),
        ip: ip.to_string(),
        port,
        family: family.to_string(),
        kind: "light".into(),
        support: Vec::new(),
        bright: 100,
        ct: 4000,
        rgb: 0,
    }
}


fn adopt_shelly(hub: &Hub, gate: &Arc<Gate>, ip: Ipv4Addr, port: u16, label: String) {
    adopt(hub, gate, format!("shelly:{ip}"), move |hub| async move {
        let port = if port == 0 { 80 } else { port };
        if let Ok(found) = drivers::shelly_devices(ip, port).await {
            for mut sight in found {
                if sight.name.is_empty() && !label.is_empty() {
                    sight.name = label.clone();
                }
                hub.observe(sight);
            }
        }
    });
}

fn refresh_known(hub: &Hub, gate: &Arc<Gate>) {
    hub.poll_media();
    for account in hub.hue_accounts() {
        let (bridge_id, ip, user) = account;
        adopt(hub, gate, format!("hue-poll:{bridge_id}"), move |hub| async move {
            match drivers::hue_lights(&ip, &user, &bridge_id).await {
                Ok(lights) => {
                    for sight in lights {
                        hub.observe(sight);
                    }
                    hub.remove(&format!("hue-bridge:{bridge_id}"));
                }
                Err(err) => eprintln!("hearth: hue {ip} status failed: {err}"),
            }
        });
    }
    for target in hub.refresh_targets() {
        let id = target.id.clone();
        let user = if target.family == "hue" {
            drivers::hue_light_parts(&target.id).and_then(|(bridge, _)| hub.hue_user(&bridge))
        } else {
            None
        };
        adopt(hub, gate, format!("poll:{id}"), move |hub| async move {
            match drivers::refresh(&target, user.as_deref()).await {
                Ok(sight) => hub.observe(sight),
                Err(_) => hub.mark_quiet(&target.id),
            }
        });
    }
}

fn adopt<F, Fut>(hub: &Hub, gate: &Arc<Gate>, key: String, work: F)
where
    F: FnOnce(Hub) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    if !gate.enter(&key) {
        return;
    }
    let hub = hub.clone();
    let gate = gate.clone();
    tauri::async_runtime::spawn(async move {
        work(hub).await;
        gate.leave(&key);
    });
}

async fn search(socket: &UdpSocket) {
    let ifaces = interfaces();
    send_each(socket, &ifaces, SocketAddr::from((SSDP, 1900)), SSDP_SEARCH).await;
    for name in QUERIES {
        let packet = drivers::mdns_query(name);
        send_each(socket, &ifaces, SocketAddr::from((MDNS, 5353)), &packet).await;
    }
    send_each(
        socket,
        &ifaces,
        SocketAddr::from((SSDP, 4001)),
        &drivers::govee_scan_packet(),
    )
    .await;
    send_each(
        socket,
        &ifaces,
        SocketAddr::from((SSDP, 4002)),
        &drivers::govee_scan_packet(),
    )
    .await;
    for (ip, broadcast) in &ifaces {
        let wiz = drivers::wiz_registration(*ip);
        let _ = socket.send_to(&wiz, SocketAddr::from((*broadcast, 38899))).await;
        let kasa = drivers::kasa_encrypt(r#"{"system":{"get_sysinfo":null}}"#);
        let _ = socket.send_to(&kasa, SocketAddr::from((*broadcast, 9999))).await;
    }
    let kasa = drivers::kasa_encrypt(r#"{"system":{"get_sysinfo":null}}"#);
    let _ = socket
        .send_to(&kasa, SocketAddr::from((Ipv4Addr::BROADCAST, 9999)))
        .await;
    let wiz = drivers::wiz_registration(ifaces.first().map(|(ip, _)| *ip).unwrap_or(Ipv4Addr::LOCALHOST));
    let _ = socket
        .send_to(&wiz, SocketAddr::from((Ipv4Addr::BROADCAST, 38899)))
        .await;
}

async fn send_each(socket: &UdpSocket, ifaces: &[(Ipv4Addr, Ipv4Addr)], dest: SocketAddr, packet: &[u8]) {
    if ifaces.is_empty() {
        let _ = socket.send_to(packet, dest).await;
        return;
    }
    for (ip, _) in ifaces {
        let reference = socket2::SockRef::from(socket);
        if reference.set_multicast_if_v4(ip).is_err() {
            continue;
        }
        let _ = socket.send_to(packet, dest).await;
    }
}

fn open_socket(port: u16) -> Result<UdpSocket, String> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))
        .map_err(|err| err.to_string())?;
    socket.set_reuse_address(true).map_err(|err| err.to_string())?;
    socket.set_broadcast(true).map_err(|err| err.to_string())?;
    let _ = socket.set_multicast_loop_v4(false);
    socket.set_nonblocking(true).map_err(|err| err.to_string())?;
    socket
        .bind(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, port)).into())
        .map_err(|err| err.to_string())?;
    if port == 5353 {
        for (ip, _) in interfaces() {
            let _ = socket.join_multicast_v4(&MDNS, &ip);
        }
        let _ = socket.join_multicast_v4(&MDNS, &Ipv4Addr::UNSPECIFIED);
    }
    let std_socket = std::net::UdpSocket::from(socket);
    UdpSocket::from_std(std_socket).map_err(|err| err.to_string())
}

fn interfaces() -> Vec<(Ipv4Addr, Ipv4Addr)> {
    let Ok(list) = get_if_addrs() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for iface in list {
        let IfAddr::V4(addr) = iface.addr else {
            continue;
        };
        if addr.ip.is_loopback() || addr.ip.is_link_local() || addr.ip.is_unspecified() {
            continue;
        }
        let broadcast = addr.broadcast.unwrap_or(Ipv4Addr::BROADCAST);
        out.push((addr.ip, broadcast));
    }
    out
}

fn from_v4(addr: SocketAddr) -> Result<Ipv4Addr, ()> {
    match addr.ip() {
        std::net::IpAddr::V4(ip) => Ok(ip),
        _ => Err(()),
    }
}

fn location_ip(location: Option<&String>, source: Option<Ipv4Addr>) -> Option<String> {
    if let Some(location) = location {
        if let Some((host, _)) = drivers::host_port_from_url(location) {
            return Some(host);
        }
    }
    source.map(|ip| ip.to_string())
}

async fn probe_neighbors(socket: &UdpSocket, hub: &Hub) {
    let targets = scan_targets();
    if targets.is_empty() {
        return;
    }
    for ip in &targets {
        let _ = socket.send_to(&[0], SocketAddr::from((*ip, 9))).await;
    }
    tokio::time::sleep(Duration::from_millis(600)).await;
    let wanted: HashSet<Ipv4Addr> = targets.into_iter().collect();
    let gateway = default_gateway();
    let mut sights = Vec::new();
    for (ip, mac) in arp_table() {
        if !wanted.contains(&ip) {
            continue;
        }
        let kind = if gateway == Some(ip) { "router" } else { "device" };
        let vendor = mac_vendor(&mac);
        sights.push(drivers::presence_sight(ip, 0, kind, "", &vendor));
    }
    let pending: Vec<Ipv4Addr> = sights
        .iter()
        .filter(|sight| sight.name.is_empty())
        .map(|sight| sight.ip.parse().unwrap_or(Ipv4Addr::UNSPECIFIED))
        .filter(|ip| !ip.is_unspecified())
        .collect();
    hub.note_neighbors(sights);
    schedule_port_scans(hub);
    if pending.is_empty() {
        return;
    }
    let hub = hub.clone();
    tauri::async_runtime::spawn(async move {
        let mut pending = pending;
        pending.retain(|ip| {
            !hub.snapshot().iter().any(|device| {
                device.ip == ip.to_string() && device.family == "network" && !device.name.is_empty()
            })
        });
        let mut jobs = tokio::task::JoinSet::new();
        for ip in pending {
            jobs.spawn_blocking(move || identify_host(ip, gateway));
        }
        while let Some(found) = jobs.join_next().await {
            if let Ok(Some(sight)) = found {
                hub.note_presence(sight);
            }
        }
    });
}

fn scan_targets() -> Vec<Ipv4Addr> {
    let Ok(list) = get_if_addrs() else {
        return Vec::new();
    };
    let mut ours = HashSet::new();
    let mut targets = Vec::new();
    for iface in list {
        let IfAddr::V4(addr) = iface.addr else {
            continue;
        };
        if !is_private(addr.ip) || ignored_iface(&iface.name) {
            continue;
        }
        ours.insert(addr.ip);
        let ip = u32::from(addr.ip);
        let mask = u32::from(addr.netmask);
        let prefix = mask.leading_ones();
        let (network, count) = if (24..=30).contains(&prefix) {
            (ip & mask, 1u32 << (32 - prefix))
        } else if prefix < 24 {
            (ip & 0xffff_ff00, 256)
        } else {
            continue;
        };
        if count > 1024 {
            continue;
        }
        for offset in 1..count.saturating_sub(1) {
            let host = Ipv4Addr::from(network.wrapping_add(offset));
            if !ours.contains(&host) && is_private(host) {
                targets.push(host);
            }
        }
    }
    targets.sort_unstable();
    targets.dedup();
    targets
}

const SERVICE_PORTS: &[(u16, &str)] = &[
    (22, "SSH"),
    (53, "DNS"),
    (80, "Web"),
    (139, "Files"),
    (443, "Web"),
    (445, "Files"),
    (515, "Printing"),
    (548, "Files"),
    (554, "Video"),
    (631, "Printing"),
    (1883, "MQTT"),
    (5000, "AirPlay"),
    (7000, "AirPlay"),
    (8008, "Cast"),
    (8009, "Cast"),
    (8060, "Roku"),
    (8080, "Web"),
    (8443, "Web"),
    (9100, "Printing"),
    (32400, "Plex"),
    (62078, "Phone sync"),
    (6466, "Android remote"),
];

fn schedule_port_scans(hub: &Hub) {
    for ip in hub.due_port_scans() {
        hub.mark_port_scan(&ip.to_string());
        let hub = hub.clone();
        tauri::async_runtime::spawn(async move {
            let services = scan_common_ports(ip).await;
            if !services.is_empty() {
                eprintln!("hearth: {ip} open {}", services.join(", "));
            }
            hub.remember_services(&ip.to_string(), services);
        });
    }
}

async fn scan_common_ports(ip: Ipv4Addr) -> Vec<String> {
    let slots = scan_slots();
    let mut jobs = tokio::task::JoinSet::new();
    for &(port, label) in SERVICE_PORTS {
        let slots = slots.clone();
        jobs.spawn(async move {
            let Ok(_permit) = slots.acquire().await else {
                return None;
            };
            let open = tokio::time::timeout(
                Duration::from_millis(300),
                TcpStream::connect((ip, port)),
            )
            .await
            .ok()
            .and_then(|result| result.ok())
            .is_some();
            if open {
                Some(format!("{port}/tcp {label}"))
            } else {
                None
            }
        });
    }
    for (port, label, payload) in udp_probes() {
        let slots = slots.clone();
        jobs.spawn(async move {
            let Ok(_permit) = slots.acquire().await else {
                return None;
            };
            if udp_replies(ip, port, payload).await {
                Some(format!("{port}/udp {label}"))
            } else {
                None
            }
        });
    }
    let mut open = Vec::new();
    while let Some(found) = jobs.join_next().await {
        if let Ok(Some(service)) = found {
            open.push(service);
        }
    }
    open.sort_by_key(service_port);
    open.dedup();
    open
}

fn service_port(service: &String) -> u16 {
    service
        .split(['/', ' '])
        .next()
        .and_then(|port| port.parse().ok())
        .unwrap_or(0)
}

fn udp_probes() -> Vec<(u16, &'static str, Vec<u8>)> {
    vec![
        (53, "DNS", dns_query("local", 1)),
        (123, "NTP", ntp_query()),
        (137, "NetBIOS", netbios_query()),
        (161, "SNMP", snmp_sysdescr()),
        (1900, "Discovery", ssdp_query()),
        (3478, "STUN", stun_query()),
        (3702, "Discovery", ws_discovery_query()),
        (5353, "mDNS", dns_query("_services._dns-sd._udp.local", 12)),
        (5355, "LLMNR", dns_query("lan", 1)),
    ]
}

async fn udp_replies(ip: Ipv4Addr, port: u16, payload: Vec<u8>) -> bool {
    let Ok(socket) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await else {
        return false;
    };
    if socket.send_to(&payload, (ip, port)).await.is_err() {
        return false;
    }
    let mut buf = [0u8; 1500];
    tokio::time::timeout(Duration::from_millis(400), socket.recv_from(&mut buf))
        .await
        .ok()
        .and_then(|result| result.ok())
        .is_some()
}

fn dns_query(name: &str, typ: u16) -> Vec<u8> {
    let mut buf = vec![0x13, 0x37, 0x01, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00];
    for label in name.split('.').filter(|label| !label.is_empty()) {
        let bytes = label.as_bytes();
        buf.push(bytes.len().min(63) as u8);
        buf.extend(bytes.iter().take(63));
    }
    buf.push(0);
    buf.extend_from_slice(&typ.to_be_bytes());
    buf.extend_from_slice(&1u16.to_be_bytes());
    buf
}

fn ntp_query() -> Vec<u8> {
    let mut packet = vec![0u8; 48];
    packet[0] = 0x1b;
    packet
}

fn netbios_query() -> Vec<u8> {
    vec![
        0x12, 0x34, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x20, b'C', b'K',
        b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A',
        b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A',
        b'A', 0x00, 0x00, 0x21, 0x00, 0x01,
    ]
}

fn ssdp_query() -> Vec<u8> {
    b"M-SEARCH * HTTP/1.1\r\n\
HOST: 239.255.255.250:1900\r\n\
MAN: \"ssdp:discover\"\r\n\
MX: 1\r\n\
ST: ssdp:all\r\n\r\n"
        .to_vec()
}

fn stun_query() -> Vec<u8> {
    let mut packet = vec![0x00, 0x01, 0x00, 0x00, 0x21, 0x12, 0xa4, 0x42];
    packet.extend_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
    packet
}

fn ws_discovery_query() -> Vec<u8> {
    b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
<e:Envelope xmlns:e=\"http://www.w3.org/2003/05/soap-envelope\" \
xmlns:w=\"http://schemas.xmlsoap.org/ws/2004/08/addressing\" \
xmlns:d=\"http://schemas.xmlsoap.org/ws/2005/04/discovery\">\
<e:Header><w:MessageID>urn:uuid:9b6f1c40-2f2a-4b1e-9c0a-6e6d0a0a0001</w:MessageID>\
<w:To>urn:schemas-xmlsoap-org:ws:2005:04:discovery</w:To>\
<w:Action>http://schemas.xmlsoap.org/ws/2005/04/discovery/Probe</w:Action></e:Header>\
<e:Body><d:Probe/></e:Body></e:Envelope>"
        .to_vec()
}

/// SNMPv2c GetRequest for sysDescr, community "public". A reply means an agent is listening.
fn snmp_sysdescr() -> Vec<u8> {
    vec![
        0x30, 0x29, 0x02, 0x01, 0x01, 0x04, 0x06, b'p', b'u', b'b', b'l', b'i', b'c', 0xa0, 0x1c,
        0x02, 0x04, 0x00, 0x00, 0x00, 0x01, 0x02, 0x01, 0x00, 0x02, 0x01, 0x00, 0x30, 0x0e, 0x30,
        0x0c, 0x06, 0x08, 0x2b, 0x06, 0x01, 0x02, 0x01, 0x01, 0x01, 0x00, 0x05, 0x00,
    ]
}

fn scan_slots() -> Arc<Semaphore> {
    use std::sync::OnceLock;
    static SLOTS: OnceLock<Arc<Semaphore>> = OnceLock::new();
    SLOTS.get_or_init(|| Arc::new(Semaphore::new(48))).clone()
}

fn ignored_iface(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name == "lo"
        || name.starts_with("docker")
        || name.starts_with("lxc")
        || name.starts_with("waydroid")
        || name.starts_with("veth")
        || name.starts_with("virbr")
        || name.starts_with("br-")
        || name.starts_with("cni")
        || name.starts_with("flannel")
}

fn is_private(ip: Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    a == 10 || (a == 172 && (16..=31).contains(&b)) || (a == 192 && b == 168)
}

fn default_gateway() -> Option<Ipv4Addr> {
    let text = std::fs::read_to_string("/proc/net/route").ok()?;
    for line in text.lines().skip(1) {
        let mut fields = line.split_whitespace();
        let _iface = fields.next()?;
        let destination = fields.next()?;
        let gateway = fields.next()?;
        if destination == "00000000" && gateway != "00000000" {
            if let Ok(value) = u32::from_str_radix(gateway, 16) {
                let bytes = value.to_le_bytes();
                return Some(Ipv4Addr::new(bytes[0], bytes[1], bytes[2], bytes[3]));
            }
        }
    }
    None
}

fn arp_table() -> Vec<(Ipv4Addr, String)> {
    let Ok(text) = std::fs::read_to_string("/proc/net/arp") else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for line in text.lines().skip(1) {
        let mut fields = line.split_whitespace();
        let Some(ip) = fields.next().and_then(|ip| ip.parse::<Ipv4Addr>().ok()) else {
            continue;
        };
        let Some(flags) = fields.nth(1).and_then(|flags| u32::from_str_radix(flags.trim_start_matches("0x"), 16).ok()) else {
            continue;
        };
        let Some(mac) = fields.next() else {
            continue;
        };
        if flags & 0x2 == 0 || mac == "00:00:00:00:00:00" {
            continue;
        }
        found.push((ip, mac.to_string()));
    }
    found
}

fn mac_vendor(mac: &str) -> String {
    let prefix: String = mac
        .chars()
        .filter(|ch| *ch != ':' && *ch != '-')
        .take(6)
        .collect::<String>()
        .to_ascii_uppercase();
    if prefix.len() < 6 {
        return String::new();
    }
    // Phones often randomize this address, which has no maker.
    let first = u8::from_str_radix(&prefix[..2], 16).unwrap_or(0);
    if first & 0x02 != 0 {
        return String::new();
    }
    oui_name(&prefix)
}

fn oui_name(prefix: &str) -> String {
    use std::sync::OnceLock;
    static OUI: OnceLock<std::collections::HashMap<String, String>> = OnceLock::new();
    let map = OUI.get_or_init(|| {
        let mut map = std::collections::HashMap::new();
        let Ok(text) = std::fs::read_to_string("/usr/share/ieee-data/oui.csv") else {
            return map;
        };
        for line in text.lines().skip(1) {
            let mut parts = line.splitn(3, ',');
            let _registry = parts.next();
            let Some(assignment) = parts.next() else { continue };
            let Some(org) = parts.next() else { continue };
            if assignment.len() == 6 {
                map.insert(assignment.to_ascii_uppercase(), short_org(org.trim_matches('"')));
            }
        }
        map
    });
    map.get(prefix).cloned().unwrap_or_default()
}

fn short_org(org: &str) -> String {
    let mut name = org.split(',').next().unwrap_or(org).trim().to_string();
    for token in [
        " Mobile Software",
        " Precision Ind",
        " Corporation Limited",
        " Corporation",
        " Electronics",
        " Corporate",
        " Foundation",
        " Technology",
        " Limited",
        " Co.",
        " Ltd",
        " Inc",
        " INTL",
    ] {
        if let Some(index) = name.find(token) {
            name.truncate(index);
        }
    }
    if let Some(rest) = name.strip_prefix("Beijing ") {
        name = rest.to_string();
    }
    if let Some(rest) = name.split('(').next() {
        name = rest.trim().to_string();
    }
    name.trim().to_string()
}

fn identify_host(ip: Ipv4Addr, gateway: Option<Ipv4Addr>) -> Option<drivers::Sighting> {
    let name = gateway
        .and_then(|server| dns_ptr(ip, server))
        .or_else(|| dns_ptr(ip, Ipv4Addr::new(127, 0, 0, 53)))
        .or_else(|| netbios_name(ip))?;
    let kind = if gateway == Some(ip) { "router" } else { "device" };
    Some(drivers::presence_sight(ip, 0, kind, &name, ""))
}

fn dns_ptr(ip: Ipv4Addr, server: Ipv4Addr) -> Option<String> {
    let octets = ip.octets();
    let labels = [
        octets[3].to_string(),
        octets[2].to_string(),
        octets[1].to_string(),
        octets[0].to_string(),
        "in-addr".into(),
        "arpa".into(),
    ];
    let mut query = vec![0x1d, 0x3e, 0x01, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00];
    for label in &labels {
        query.push(label.len() as u8);
        query.extend(label.as_bytes());
    }
    query.extend_from_slice(&[0, 0, 12, 0, 1]);
    let socket = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.set_read_timeout(Some(Duration::from_millis(400))).ok()?;
    socket.send_to(&query, (server, 53)).ok()?;
    let mut buf = [0u8; 512];
    let (size, _) = socket.recv_from(&mut buf).ok()?;
    let name = dns_ptr_rdata(&buf[..size])?;
    let tidy = drivers::tidy_host_name(&name);
    if tidy.is_empty() { None } else { Some(tidy) }
}

fn dns_ptr_rdata(packet: &[u8]) -> Option<String> {
    if packet.len() < 12 {
        return None;
    }
    let answers = u16::from_be_bytes([packet[6], packet[7]]) as usize;
    if answers == 0 {
        return None;
    }
    let mut pos = 12usize;
    let questions = u16::from_be_bytes([packet[4], packet[5]]) as usize;
    for _ in 0..questions {
        pos = dns_skip_name(packet, pos)?;
        pos = pos.checked_add(4)?;
    }
    for _ in 0..answers {
        pos = dns_skip_name(packet, pos)?;
        if pos + 10 > packet.len() {
            return None;
        }
        let typ = u16::from_be_bytes([packet[pos], packet[pos + 1]]);
        let len = u16::from_be_bytes([packet[pos + 8], packet[pos + 9]]) as usize;
        pos += 10;
        if pos + len > packet.len() {
            return None;
        }
        if typ == 12 {
            return dns_read_name(packet, pos);
        }
        pos += len;
    }
    None
}

fn dns_skip_name(packet: &[u8], mut pos: usize) -> Option<usize> {
    let mut hops = 0;
    loop {
        if pos >= packet.len() || hops > 16 {
            return None;
        }
        let len = packet[pos];
        if len == 0 {
            return Some(pos + 1);
        }
        if len & 0xc0 == 0xc0 {
            return Some(pos + 2);
        }
        pos += 1 + len as usize;
        hops += 1;
    }
}

fn dns_read_name(packet: &[u8], mut pos: usize) -> Option<String> {
    let mut name = String::new();
    let mut hops = 0;
    loop {
        if pos >= packet.len() || hops > 16 {
            return None;
        }
        let len = packet[pos] as usize;
        if len == 0 {
            break;
        }
        if packet[pos] & 0xc0 == 0xc0 {
            if pos + 1 >= packet.len() {
                return None;
            }
            let pointer = (((packet[pos] as usize) & 0x3f) << 8) | packet[pos + 1] as usize;
            let rest = dns_read_name(packet, pointer)?;
            if !name.is_empty() && !rest.is_empty() {
                name.push('.');
            }
            name.push_str(&rest);
            break;
        }
        pos += 1;
        if pos + len > packet.len() {
            return None;
        }
        if !name.is_empty() {
            name.push('.');
        }
        name.push_str(&String::from_utf8_lossy(&packet[pos..pos + len]));
        pos += len;
        hops += 1;
    }
    Some(name)
}

fn netbios_name(ip: Ipv4Addr) -> Option<String> {
    let query = [
        0x12, 0x34, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x20, b'C', b'K',
        b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A',
        b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A',
        b'A', 0x00, 0x00, 0x21, 0x00, 0x01,
    ];
    let socket = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.set_read_timeout(Some(Duration::from_millis(400))).ok()?;
    socket.send_to(&query, (ip, 137)).ok()?;
    let mut buf = [0u8; 512];
    let (size, _) = socket.recv_from(&mut buf).ok()?;
    let text = &buf[..size];
    let start = text.windows(2).position(|pair| pair == [0x00, 0x21])? + 12;
    if start >= text.len() {
        return None;
    }
    let count = text[start] as usize;
    let mut best = String::new();
    for index in 0..count {
        let at = start + 1 + index * 18;
        if at + 16 > text.len() {
            break;
        }
        let raw = String::from_utf8_lossy(&text[at..at + 15]).trim().to_string();
        if raw.is_empty() || raw.chars().all(|ch| ch.is_ascii_hexdigit()) {
            continue;
        }
        if raw.starts_with("BRW") || raw.starts_with("BRN") {
            return Some("Brother printer".into());
        }
        if best.is_empty() {
            best = raw;
        }
    }
    if best.is_empty() { None } else { Some(drivers::tidy_host_name(&best)) }
}

fn wemo_serial(usn: &str) -> String {
    let token = usn.split("::").next().unwrap_or(usn);
    token
        .rsplit('-')
        .next()
        .unwrap_or(token)
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .collect()
}
