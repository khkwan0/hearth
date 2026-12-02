//! LAN protocols besides Yeelight: Kasa, Shelly, Wemo, WLED, Tasmota, WiZ, Govee, and Hue.

use crate::protocol::{hsv_to_rgb, pack_rgb};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};
use tokio::time::timeout;

const IO: Duration = Duration::from_millis(900);

#[derive(Debug, Clone)]
pub struct Sighting {
    pub id: String,
    pub ip: String,
    pub port: u16,
    pub family: String,
    pub kind: String,
    pub model: String,
    pub fw_ver: String,
    pub name: String,
    pub support: Vec<String>,
    pub power: String,
    pub bright: u8,
    pub color_mode: u8,
    pub ct: u32,
    pub rgb: u32,
    pub hue: u16,
    pub sat: u8,
    pub live: bool,
    pub reachable: bool,
}

impl Sighting {
    fn blank(id: &str, ip: &str, port: u16, family: &str, kind: &str) -> Self {
        Self {
            id: id.to_string(),
            ip: ip.to_string(),
            port,
            family: family.to_string(),
            kind: kind.to_string(),
            model: String::new(),
            fw_ver: String::new(),
            name: String::new(),
            support: Vec::new(),
            power: "off".into(),
            bright: 100,
            color_mode: 0,
            ct: 4000,
            rgb: 0x00FF_FFFF,
            hue: 180,
            sat: 0,
            live: false,
            reachable: true,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Target {
    pub id: String,
    pub ip: String,
    pub port: u16,
    pub family: String,
    pub kind: String,
    pub support: Vec<String>,
    pub bright: u8,
    pub ct: u32,
    pub rgb: u32,
}

pub async fn probe(ip: Ipv4Addr, port: u16) -> Result<Sighting, String> {
    if port == 55443 {
        return Err("port 55443".into());
    }
    let try_kasa = port == 0 || port == 9999;
    let try_wiz = port == 0 || port == 38899;
    let try_govee = port == 0 || port == 4003;
    let try_http = port == 0 || ![9999, 38899, 4003, 55443].contains(&port);
    let http_port = if port == 0 { 80 } else { port };
    let (kasa, wiz, govee, http) = tokio::join!(
        async {
            if try_kasa {
                kasa_query(ip).await.ok()
            } else {
                None
            }
        },
        async {
            if try_wiz {
                wiz_pilot(ip).await.ok()
            } else {
                None
            }
        },
        async {
            if try_govee {
                govee_status(ip, "").await.ok()
            } else {
                None
            }
        },
        async {
            if try_http {
                http_identify(ip, http_port).await.ok()
            } else {
                None
            }
        },
    );
    kasa.or(wiz)
        .or(govee)
        .or(http)
        .ok_or_else(|| "Nothing at that address answered.".into())
}

pub async fn command(target: &Target, method: &str, params: &Value) -> Result<Sighting, String> {
    let ip: Ipv4Addr = target
        .ip
        .parse()
        .map_err(|_| "That device has no usable address.".to_string())?;
    match target.family.as_str() {
        "kasa" => {
            kasa_set(ip, target, method, params).await?;
            finish(target, method, params, kasa_query(ip).await)
        }
        "shelly" => {
            shelly_set(ip, target, method, params).await?;
            let found = shelly_read(ip, target.port).await.unwrap_or_default();
            Ok(pick(&found, &target.id).unwrap_or_else(|| echo(target, method, params)))
        }
        "wemo" => {
            wemo_set(ip, target.port, method, params).await?;
            finish(
                target,
                method,
                params,
                wemo_state(ip, target.port, &target.id, "").await,
            )
        }
        "wled" => {
            wled_set(ip, target.port, method, params).await?;
            finish(target, method, params, wled_state(ip, target.port).await)
        }
        "tasmota" => {
            tasmota_set(ip, target, method, params).await?;
            let found = tasmota_read(ip, target.port).await.unwrap_or_default();
            Ok(pick(&found, &target.id).unwrap_or_else(|| echo(target, method, params)))
        }
        "wiz" => {
            wiz_set(ip, method, params).await?;
            finish(target, method, params, wiz_pilot(ip).await)
        }
        "govee" => {
            govee_set(ip, method, params).await?;
            finish(target, method, params, govee_status(ip, "").await)
        }
        other => Err(format!("Hearth cannot control {other} devices yet.")),
    }
}

pub fn hue_light_parts(id: &str) -> Option<(String, String)> {
    let rest = id.strip_prefix("hue:")?;
    let (bridge, light) = rest.split_once(':')?;
    if bridge.is_empty() || light.is_empty() {
        return None;
    }
    Some((bridge.to_string(), light.to_string()))
}

pub async fn command_hue(
    target: &Target,
    method: &str,
    params: &Value,
    bridge_id: &str,
    username: &str,
) -> Result<Sighting, String> {
    let light = hue_light_parts(&target.id)
        .map(|(_, light)| light)
        .ok_or_else(|| "That Hue light id is not usable.".to_string())?;
    hue_set(&target.ip, username, &light, method, params).await?;
    let found = hue_lights(&target.ip, username, bridge_id)
        .await
        .unwrap_or_default();
    Ok(pick(&found, &target.id).unwrap_or_else(|| echo(target, method, params)))
}

pub async fn refresh(target: &Target, hue_user: Option<&str>) -> Result<Sighting, String> {
    let ip: Ipv4Addr = target
        .ip
        .parse()
        .map_err(|_| "That device has no usable address.".to_string())?;
    match target.family.as_str() {
        "kasa" => {
            let mut sight = kasa_query(ip).await?;
            sight.id = target.id.clone();
            Ok(sight)
        }
        "shelly" => shelly_read(ip, target.port)
            .await?
            .into_iter()
            .find(|sight| sight.id == target.id)
            .ok_or_else(|| "That Shelly channel is gone.".to_string()),
        "wemo" => wemo_state(ip, target.port, &target.id, "").await,
        "wled" => wled_state(ip, target.port).await,
        "tasmota" => tasmota_read(ip, target.port)
            .await?
            .into_iter()
            .find(|sight| sight.id == target.id)
            .ok_or_else(|| "That Tasmota channel is gone.".to_string()),
        "wiz" => wiz_pilot(ip).await,
        "govee" => govee_status(ip, "").await,
        "hue" => {
            let user = hue_user.ok_or_else(|| "The Hue bridge is not paired.".to_string())?;
            let (bridge, _) = hue_light_parts(&target.id)
                .ok_or_else(|| "That Hue light id is not usable.".to_string())?;
            hue_lights(&ip.to_string(), user, &bridge)
                .await?
                .into_iter()
                .find(|sight| sight.id == target.id)
                .ok_or_else(|| "The Hue bridge no longer lists that light.".to_string())
        }
        other => Err(format!("No status read for {other}.")),
    }
}

fn finish(
    target: &Target,
    method: &str,
    params: &Value,
    result: Result<Sighting, String>,
) -> Result<Sighting, String> {
    match result {
        Ok(mut sight) => {
            sight.id = target.id.clone();
            if sight.support.is_empty() {
                sight.support = target.support.clone();
            }
            Ok(sight)
        }
        Err(_) => Ok(echo(target, method, params)),
    }
}

fn pick(found: &[Sighting], id: &str) -> Option<Sighting> {
    found.iter().find(|sight| sight.id == id).cloned()
}

fn echo(target: &Target, method: &str, params: &Value) -> Sighting {
    let mut sight = Sighting::blank(
        &target.id,
        &target.ip,
        target.port,
        &target.family,
        &target.kind,
    );
    sight.support = target.support.clone();
    sight.bright = target.bright;
    sight.ct = target.ct;
    sight.rgb = target.rgb;
    match method {
        "set_power" => {
            if let Some(power) = param_str(params, 0) {
                sight.power = power;
            }
        }
        "toggle" => sight.power = "on".into(),
        "set_bright" => {
            if let Some(bright) = param_u64(params, 0) {
                sight.bright = bright.clamp(1, 100) as u8;
            }
        }
        "set_ct_abx" => {
            if let Some(ct) = param_u64(params, 0) {
                sight.ct = ct.clamp(1700, 6500) as u32;
                sight.color_mode = 2;
            }
        }
        "set_rgb" => {
            if let Some(rgb) = param_u64(params, 0) {
                sight.rgb = rgb as u32;
                sight.color_mode = 1;
            }
        }
        "set_hsv" => {
            if let (Some(hue), Some(sat)) = (param_u64(params, 0), param_u64(params, 1)) {
                sight.hue = (hue % 360) as u16;
                sight.sat = sat.clamp(0, 100) as u8;
                sight.color_mode = 3;
                let (red, green, blue) = hsv_to_rgb(sight.hue, sight.sat, sight.bright.max(1));
                sight.rgb = pack_rgb(red, green, blue);
            }
        }
        "set_name" => {
            if let Some(name) = param_str(params, 0) {
                sight.name = name;
            }
        }
        _ => {}
    }
    sight
}

pub fn parse_ssdp(text: &str) -> HashMap<String, String> {
    let mut headers = HashMap::new();
    for line in text.lines() {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
    }
    headers
}

pub fn host_port_from_url(url: &str) -> Option<(String, u16)> {
    let rest = url.trim().strip_prefix("http://")?;
    let hostport = rest.split('/').next().unwrap_or(rest);
    if let Some((host, port)) = hostport.split_once(':') {
        Some((host.to_string(), port.parse().ok()?))
    } else if hostport.is_empty() {
        None
    } else {
        Some((hostport.to_string(), 80))
    }
}

pub fn xml_text(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = start + xml[start..].find(&close)?;
    let text = xml[start..end]
        .trim()
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"");
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

#[derive(Debug, Clone)]
pub struct ServiceHit {
    pub service: String,
    pub instance: String,
    pub host: String,
    pub ip: Option<Ipv4Addr>,
    pub port: u16,
    pub txt: Vec<String>,
}

pub fn mdns_services(packet: &[u8]) -> Vec<ServiceHit> {
    let records = parse_dns(packet);
    if records.is_empty() {
        return Vec::new();
    }
    let mut hits = Vec::new();
    for record in &records {
        if record.typ != 12 {
            continue;
        }
        let Some(instance) = dns_name_at(&record.data, 0, packet) else {
            continue;
        };
        hits.push(ServiceHit {
            service: record.name.clone(),
            instance,
            host: String::new(),
            ip: None,
            port: 80,
            txt: Vec::new(),
        });
    }
    if hits.is_empty() {
        for record in &records {
            if record.typ == 33 && record.name.contains("._") {
                hits.push(ServiceHit {
                    service: record.name.split('.').skip(1).collect::<Vec<_>>().join("."),
                    instance: record.name.clone(),
                    host: String::new(),
                    ip: None,
                    port: 80,
                    txt: Vec::new(),
                });
            }
        }
    }
    for hit in &mut hits {
        if let Some(srv) = records
            .iter()
            .find(|record| record.typ == 33 && names_match(&record.name, &hit.instance))
        {
            if srv.data.len() >= 6 {
                hit.port = u16::from_be_bytes([srv.data[4], srv.data[5]]);
                if let Some(host) = dns_name_at(&srv.data, 6, packet) {
                    hit.host = host;
                }
            }
        }
        if let Some(txt) = records
            .iter()
            .find(|record| record.typ == 16 && names_match(&record.name, &hit.instance))
        {
            hit.txt = txt_strings(&txt.data);
        }
        let host = if hit.host.is_empty() {
            hit.instance.clone()
        } else {
            hit.host.clone()
        };
        if let Some(addr) = records.iter().find(|record| {
            record.typ == 1 && (names_match(&record.name, &host) || names_match(&record.name, &hit.host))
        }) {
            if addr.data.len() == 4 {
                hit.ip = Some(Ipv4Addr::new(
                    addr.data[0],
                    addr.data[1],
                    addr.data[2],
                    addr.data[3],
                ));
            }
        }
    }
    hits
}

/// A device hostname from an mDNS packet, such as `Kens-iPhone-13-Pro-Max.local`.
pub fn mdns_hostname(packet: &[u8]) -> Option<String> {
    let mut fallback = None;
    for record in parse_dns(packet) {
        let candidates = if record.typ == 12 {
            dns_name_at(&record.data, 0, packet).into_iter().collect::<Vec<_>>()
        } else {
            vec![record.name.clone()]
        };
        for candidate in candidates {
            let lower = candidate.to_ascii_lowercase();
            if lower.starts_with('_') {
                continue;
            }
            let tidy = tidy_host_name(&instance_label(&candidate));
            if tidy.is_empty() {
                continue;
            }
            if lower.ends_with(".local") && !lower.contains("._") {
                return Some(tidy);
            }
            if fallback.is_none() {
                fallback = Some(tidy);
            }
        }
    }
    fallback
}

pub fn mdns_query(name: &str) -> Vec<u8> {
    let mut buf = vec![0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    for label in name.split('.').filter(|label| !label.is_empty()) {
        let bytes = label.as_bytes();
        buf.push(bytes.len().min(63) as u8);
        buf.extend(bytes.iter().take(63));
    }
    buf.push(0);
    buf.extend_from_slice(&12u16.to_be_bytes());
    buf.extend_from_slice(&1u16.to_be_bytes());
    buf
}

fn names_match(left: &str, right: &str) -> bool {
    left.eq_ignore_ascii_case(right)
}

struct DnsRecord {
    name: String,
    typ: u16,
    data: Vec<u8>,
}

fn parse_dns(packet: &[u8]) -> Vec<DnsRecord> {
    if packet.len() < 12 {
        return Vec::new();
    }
    let counts = [
        u16::from_be_bytes([packet[4], packet[5]]) as usize,
        u16::from_be_bytes([packet[6], packet[7]]) as usize,
        u16::from_be_bytes([packet[8], packet[9]]) as usize,
        u16::from_be_bytes([packet[10], packet[11]]) as usize,
    ];
    if counts.iter().sum::<usize>() > 80 {
        return Vec::new();
    }
    let mut pos = 12usize;
    let mut out = Vec::new();
    for (section, count) in counts.into_iter().enumerate() {
        for _ in 0..count {
            let Some((name, next)) = read_name(packet, pos) else {
                return out;
            };
            pos = next;
            if section == 0 {
                if pos + 4 > packet.len() {
                    return out;
                }
                pos += 4;
                continue;
            }
            if pos + 10 > packet.len() {
                return out;
            }
            let typ = u16::from_be_bytes([packet[pos], packet[pos + 1]]);
            let rdlen = u16::from_be_bytes([packet[pos + 8], packet[pos + 9]]) as usize;
            pos += 10;
            if pos + rdlen > packet.len() {
                return out;
            }
            out.push(DnsRecord {
                name,
                typ,
                data: packet[pos..pos + rdlen].to_vec(),
            });
            pos += rdlen;
        }
    }
    out
}

fn read_name(packet: &[u8], start: usize) -> Option<(String, usize)> {
    let mut labels = Vec::new();
    let mut pos = start;
    let mut end = start;
    let mut jumped = false;
    let mut hops = 0u8;
    loop {
        if hops > 16 || pos >= packet.len() {
            return None;
        }
        hops += 1;
        let len = packet[pos];
        if len == 0 {
            if !jumped {
                end = pos + 1;
            }
            break;
        }
        if len & 0xC0 == 0xC0 {
            if pos + 1 >= packet.len() {
                return None;
            }
            if !jumped {
                end = pos + 2;
            }
            let ptr = (((len as usize) & 0x3F) << 8) | packet[pos + 1] as usize;
            pos = ptr;
            jumped = true;
            continue;
        }
        let size = len as usize;
        if pos + 1 + size > packet.len() {
            return None;
        }
        labels.push(String::from_utf8_lossy(&packet[pos + 1..pos + 1 + size]).into_owned());
        pos += 1 + size;
        if !jumped {
            end = pos;
        }
    }
    Some((labels.join("."), end))
}

fn dns_name_at(data: &[u8], offset: usize, packet: &[u8]) -> Option<String> {
    if offset >= data.len() {
        return None;
    }
    // Pointers inside record data refer to the full packet. Copying the name
    // bytes into a small buffer only works when the name is uncompressed.
    if data[offset] & 0xC0 == 0xC0 {
        return read_name(packet, pointer_target(data, offset)?).map(|(name, _)| name);
    }
    read_name(data, offset).map(|(name, _)| name)
}

fn pointer_target(data: &[u8], offset: usize) -> Option<usize> {
    if offset + 1 >= data.len() {
        return None;
    }
    let len = data[offset];
    if len & 0xC0 != 0xC0 {
        return None;
    }
    Some((((len as usize) & 0x3F) << 8) | data[offset + 1] as usize)
}

fn txt_strings(data: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos < data.len() {
        let len = data[pos] as usize;
        pos += 1;
        if pos + len > data.len() {
            break;
        }
        out.push(String::from_utf8_lossy(&data[pos..pos + len]).into_owned());
        pos += len;
    }
    out
}

pub fn instance_label(instance: &str) -> String {
    instance
        .split('.')
        .next()
        .unwrap_or(instance)
        .replace("\\032", " ")
}

/// A TV, phone, printer, or other host that announced itself, but that Hearth does not control.
pub fn presence_from_mdns(hit: &ServiceHit) -> Option<Sighting> {
    let ip = hit.ip?;
    let service = hit.service.to_ascii_lowercase();
    let instance = hit.instance.to_ascii_lowercase();
    let blob = format!("{service} {instance} {}", hit.txt.join(" ").to_ascii_lowercase());
    if blob.contains("yeelight")
        || blob.contains("shelly")
        || blob.contains("tasmota")
        || blob.contains("_wled.")
        || blob.contains("_hue.")
        || blob.contains("wiz")
        || blob.contains("govee")
    {
        return None;
    }
    let kind = mdns_kind(&service, &blob)?;
    let name = txt_value(&hit.txt, "fn")
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| instance_label(&hit.instance));
    let model = friendly_model(
        txt_value(&hit.txt, "md")
            .or_else(|| txt_value(&hit.txt, "am"))
            .or_else(|| txt_value(&hit.txt, "model"))
            .or_else(|| txt_value(&hit.txt, "usb_MDL"))
            .or_else(|| txt_value(&hit.txt, "ty"))
            .unwrap_or(""),
    );
    let kind = refine_kind(kind, &format!("{name} {model} {blob}"));
    Some(presence_sight(ip, hit.port, kind, &name, &model))
}

pub fn presence_from_ssdp(headers: &HashMap<String, String>, source: Option<Ipv4Addr>) -> Option<Sighting> {
    let server = headers.get("server").map(String::as_str).unwrap_or("");
    let st = headers.get("st").map(String::as_str).unwrap_or("");
    let usn = headers.get("usn").map(String::as_str).unwrap_or("");
    let blob = format!("{server} {st} {usn}").to_ascii_lowercase();
    if blob.contains("yeelight")
        || blob.contains("wifi_bulb")
        || blob.contains("hue")
        || blob.contains("philips")
        || blob.contains("belkin")
        || blob.contains("shelly")
        || blob.contains("tasmota")
        || blob.contains("wiz")
        || blob.contains("govee")
        || blob.contains("wled")
    {
        return None;
    }
    let kind = if blob.contains("printer") || blob.contains(":device:printer") || blob.contains("ipp") {
        "printer"
    } else if blob.contains("mediarenderer")
        || blob.contains("dial")
        || blob.contains("roku")
        || blob.contains("webos")
        || blob.contains("bravia")
        || blob.contains("smarttv")
        || blob.contains("tizen")
        || blob.contains("androidtv")
    {
        "tv"
    } else if blob.contains("sonos") || blob.contains("speaker") {
        "speaker"
    } else if blob.contains("internetgateway") || blob.contains("wanconnection") || blob.contains("fritz") {
        "router"
    } else if blob.contains("mediaserver") {
        "computer"
    } else {
        return None;
    };
    let ip = headers
        .get("location")
        .and_then(|location| host_port_from_url(location))
        .and_then(|(host, _)| host.parse().ok())
        .or(source)?;
    let port = headers
        .get("location")
        .and_then(|location| host_port_from_url(location))
        .map(|(_, port)| port)
        .unwrap_or(0);
    let name = server.split("UPnP").next().unwrap_or(server).trim().trim_matches('/');
    Some(presence_sight(ip, port, kind, name, ""))
}

pub async fn upnp_identity(location: &str) -> Option<(String, String)> {
    let rest = location.trim().strip_prefix("http://")?;
    let (hostport, path) = rest.split_once('/').unwrap_or((rest, ""));
    let path = format!("/{path}");
    let (host, port) = if let Some((host, port)) = hostport.split_once(':') {
        (host, port.parse().ok()?)
    } else {
        (hostport, 80)
    };
    let ip: Ipv4Addr = host.parse().ok()?;
    let body = http("GET", ip, port, &path, None, "").await.ok()?;
    let name = xml_text(&body, "friendlyName").unwrap_or_default();
    let model = xml_text(&body, "modelName").unwrap_or_default();
    if name.is_empty() && model.is_empty() {
        None
    } else {
        Some((name, model))
    }
}

pub fn presence_sight(ip: Ipv4Addr, port: u16, kind: &str, name: &str, model: &str) -> Sighting {
    let mut sight = Sighting::blank(&format!("net:{ip}"), &ip.to_string(), port, "network", kind);
    sight.name = tidy_host_name(name);
    sight.model = friendly_model(model);
    if sight.model.eq_ignore_ascii_case(&sight.name) {
        sight.model.clear();
    }
    sight.support = vec!["presence".into()];
    sight.power.clear();
    sight.bright = 0;
    sight.rgb = 0;
    sight.sat = 0;
    sight
}

pub fn tidy_host_name(raw: &str) -> String {
    let mut name = raw.trim().trim_matches('"').trim_end_matches('.').to_string();
    for suffix in [".local.net", ".local", ".lan", ".home"] {
        if let Some(stripped) = name.to_ascii_lowercase().strip_suffix(suffix) {
            name.truncate(stripped.len());
        }
    }
    name = name.replace("\\032", " ");
    if !name.contains(' ') && !name.contains('’') && name.matches('-').count() >= 2 {
        name = name.replace('-', " ");
    }
    if !name.is_empty() && name.chars().all(|ch| !ch.is_uppercase()) {
        let mut titled = String::new();
        for (index, word) in name.split_whitespace().enumerate() {
            if index > 0 {
                titled.push(' ');
            }
            let mut chars = word.chars();
            if let Some(first) = chars.next() {
                titled.extend(first.to_uppercase());
                titled.extend(chars);
            }
        }
        name = titled;
    }
    let name = name.trim().to_string();
    if !plausible_name(&name) {
        return String::new();
    }
    name
}

fn plausible_name(name: &str) -> bool {
    if name.len() < 2 || name.len() > 48 {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    if lower.contains('@')
        || lower.contains(':')
        || lower.contains("fe80")
        || lower.contains("supportsrp")
        || lower.contains("..")
    {
        return false;
    }
    name.chars().any(|ch| ch.is_alphabetic())
}

fn mdns_kind(service: &str, blob: &str) -> Option<&'static str> {
    if service.contains("_googlecast.")
        || service.contains("_androidtvremote")
        || service.contains("_dial.")
        || blob.contains("appletv")
    {
        Some("tv")
    } else if service.contains("_ipp.")
        || service.contains("_ipps.")
        || service.contains("_printer.")
        || service.contains("_pdl-datastream.")
    {
        Some("printer")
    } else if service.contains("_airplay.")
        || service.contains("_raop.")
        || service.contains("_spotify-connect.")
        || service.contains("_sonos.")
    {
        Some("speaker")
    } else if service.contains("_apple-mobdev") {
        Some("phone")
    } else if service.contains("_companion-link.") || service.contains("_device-info.") {
        Some("device")
    } else if service.contains("_smb.")
        || service.contains("_workstation.")
        || service.contains("_sftp-ssh.")
        || service.contains("_ssh.")
        || service.contains("_adisk.")
    {
        Some("computer")
    } else {
        None
    }
}

fn refine_kind<'a>(kind: &'a str, blob: &str) -> &'a str {
    let blob = blob.to_ascii_lowercase();
    if blob.contains("iphone") || blob.contains("ipad") {
        return "phone";
    }
    if blob.contains("appletv") || blob.contains("chromecast") || blob.contains("bravia") || blob.contains("smarttv") {
        return "tv";
    }
    if blob.contains("macbook") || blob.contains("imac") || blob.contains("macmini") || blob.contains("macpro") {
        return "computer";
    }
    if blob.contains("homepod") || blob.contains("audioaccessory") {
        return "speaker";
    }
    kind
}

fn friendly_model(model: &str) -> String {
    let trimmed = model.trim().trim_matches('"');
    if trimmed.is_empty() {
        return String::new();
    }
    let compact: String = trimmed.chars().filter(|ch| ch.is_ascii_alphanumeric()).collect();
    let lower = compact.to_ascii_lowercase();
    let named = if lower.starts_with("macbookair") {
        "MacBook Air"
    } else if lower.starts_with("macbookpro") {
        "MacBook Pro"
    } else if lower.starts_with("macmini") {
        "Mac mini"
    } else if lower.starts_with("macpro") {
        "Mac Pro"
    } else if lower.starts_with("imac") {
        "iMac"
    } else if lower.starts_with("iphone") {
        "iPhone"
    } else if lower.starts_with("ipad") {
        "iPad"
    } else if lower.starts_with("appletv") {
        "Apple TV"
    } else if lower.starts_with("audioaccessory") {
        "HomePod"
    } else {
        ""
    };
    if !named.is_empty() {
        return named.to_string();
    }
    trimmed.replace("AudioAccessory", "HomePod").replace("AppleTV", "Apple TV")
}

fn txt_value<'a>(txt: &'a [String], key: &str) -> Option<&'a str> {
    txt.iter().find_map(|item| {
        let (name, value) = item.split_once('=')?;
        if name.eq_ignore_ascii_case(key) {
            Some(value)
        } else {
            None
        }
    })
}

fn mac_key(mac: &str) -> String {
    mac.chars()
        .filter(|ch| ch.is_ascii_hexdigit())
        .collect::<String>()
        .to_ascii_lowercase()
}

async fn http(
    method: &str,
    ip: Ipv4Addr,
    port: u16,
    path: &str,
    body: Option<&[u8]>,
    content_type: &str,
) -> Result<String, String> {
    let addr = SocketAddr::new(IpAddr::V4(ip), port);
    let connect = timeout(IO, TcpStream::connect(addr))
        .await
        .map_err(|_| "timed out".to_string())?
        .map_err(|_| "connection refused".to_string())?;
    let mut stream = connect;
    let host = if port == 80 {
        ip.to_string()
    } else {
        format!("{ip}:{port}")
    };
    let mut head = format!("{method} {path} HTTP/1.0\r\nHost: {host}\r\nConnection: close\r\n");
    if let Some(body) = body {
        head.push_str(&format!(
            "Content-Type: {content_type}\r\nContent-Length: {}\r\n",
            body.len()
        ));
    }
    head.push_str("\r\n");
    stream
        .write_all(head.as_bytes())
        .await
        .map_err(|_| "write failed".to_string())?;
    if let Some(body) = body {
        stream
            .write_all(body)
            .await
            .map_err(|_| "write failed".to_string())?;
    }
    let mut buf = Vec::new();
    timeout(IO, stream.read_to_end(&mut buf))
        .await
        .map_err(|_| "timed out".to_string())?
        .map_err(|_| "read failed".to_string())?;
    let text = String::from_utf8_lossy(&buf);
    let (status, rest) = text
        .split_once("\r\n")
        .ok_or_else(|| "empty response".to_string())?;
    let code = status
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or(0);
    let body = rest
        .split_once("\r\n\r\n")
        .map(|(_, body)| body)
        .unwrap_or("")
        .trim()
        .to_string();
    if !(200..300).contains(&code) {
        if code == 401 || code == 403 {
            return Err("locked".into());
        }
        return Err(format!("HTTP {code}"));
    }
    Ok(body)
}

async fn http_identify(ip: Ipv4Addr, port: u16) -> Result<Sighting, String> {
    if let Ok(found) = shelly_read(ip, port).await {
        if let Some(first) = found.into_iter().next() {
            return Ok(first);
        }
    }
    if let Ok(found) = wled_state(ip, port).await {
        return Ok(found);
    }
    if let Ok(found) = tasmota_read(ip, port).await {
        if let Some(first) = found.into_iter().next() {
            return Ok(first);
        }
    }
    if let Ok(info) = hue_describe(&ip.to_string()).await {
        return Ok(hue_bridge_sighting(
            &info.bridge_id,
            &ip.to_string(),
            &info.name,
            &info.model,
            &info.fw,
        ));
    }
    Err("no http device".into())
}

pub struct HueInfo {
    pub bridge_id: String,
    pub name: String,
    pub model: String,
    pub fw: String,
}

pub async fn hue_describe(ip: &str) -> Result<HueInfo, String> {
    let addr: Ipv4Addr = ip.parse().map_err(|_| "bad ip".to_string())?;
    let body = http("GET", addr, 80, "/api/config", None, "").await?;
    let value: Value = serde_json::from_str(&body).map_err(|_| "not a hue bridge".to_string())?;
    let bridge_id = value
        .get("bridgeid")
        .and_then(|item| item.as_str())
        .ok_or_else(|| "not a hue bridge".to_string())?
        .to_string();
    Ok(HueInfo {
        bridge_id,
        name: value
            .get("name")
            .and_then(|item| item.as_str())
            .unwrap_or("Hue")
            .to_string(),
        model: value
            .get("modelid")
            .and_then(|item| item.as_str())
            .unwrap_or("")
            .to_string(),
        fw: value
            .get("swversion")
            .and_then(|item| item.as_str())
            .unwrap_or("")
            .to_string(),
    })
}

pub fn hue_bridge_sighting(bridge_id: &str, ip: &str, name: &str, model: &str, fw: &str) -> Sighting {
    let mut sight = Sighting::blank(
        &format!("hue-bridge:{bridge_id}"),
        ip,
        80,
        "hue-bridge",
        "bridge",
    );
    sight.name = if name.is_empty() {
        "Hue bridge".into()
    } else {
        name.to_string()
    };
    sight.model = model.to_string();
    sight.fw_ver = fw.to_string();
    sight.support = vec!["pair".into()];
    sight.live = true;
    sight
}

pub async fn hue_pair(ip: &str) -> Result<String, String> {
    let addr: Ipv4Addr = ip.parse().map_err(|_| "The Hue bridge address is not usable.".to_string())?;
    let body = json!({"devicetype": "hearth#desktop"}).to_string();
    let text = http(
        "POST",
        addr,
        80,
        "/api",
        Some(body.as_bytes()),
        "application/json",
    )
    .await
    .map_err(|_| "The Hue bridge did not answer.".to_string())?;
    let value: Value = serde_json::from_str(&text).map_err(|_| "The Hue bridge sent an unexpected reply.".to_string())?;
    let item = value
        .as_array()
        .and_then(|items| items.first())
        .ok_or_else(|| "The Hue bridge sent an unexpected reply.".to_string())?;
    if let Some(username) = item.pointer("/success/username").and_then(|item| item.as_str()) {
        return Ok(username.to_string());
    }
    let code = item.pointer("/error/type").and_then(|item| item.as_i64());
    if code == Some(101) {
        return Err("Press the link button on the Hue bridge, then choose Pair again.".into());
    }
    Err("The Hue bridge refused pairing.".into())
}

pub async fn hue_lights(ip: &str, username: &str, bridge_id: &str) -> Result<Vec<Sighting>, String> {
    let addr: Ipv4Addr = ip.parse().map_err(|_| "bad ip".to_string())?;
    let path = format!("/api/{username}/lights");
    let body = http("GET", addr, 80, &path, None, "").await?;
    let value: Value = serde_json::from_str(&body).map_err(|_| "Hue lights were unreadable.".to_string())?;
    let map = value
        .as_object()
        .ok_or_else(|| "Hue lights were unreadable.".to_string())?;
    if map.contains_key("error") {
        return Err("The Hue bridge rejected the saved login. Pair it again.".into());
    }
    let mut lights = Vec::new();
    for (id, light) in map {
        lights.push(hue_light(bridge_id, ip, id, light));
    }
    lights.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(lights)
}

fn hue_light(bridge_id: &str, ip: &str, id: &str, light: &Value) -> Sighting {
    let mut sight = Sighting::blank(&format!("hue:{bridge_id}:{id}"), ip, 80, "hue", "light");
    sight.name = light
        .get("name")
        .and_then(|item| item.as_str())
        .unwrap_or("")
        .to_string();
    sight.model = light
        .get("modelid")
        .and_then(|item| item.as_str())
        .or_else(|| light.get("type").and_then(|item| item.as_str()))
        .unwrap_or("")
        .to_string();
    sight.fw_ver = light
        .get("swversion")
        .and_then(|item| item.as_str())
        .unwrap_or("")
        .to_string();
    let state = light.get("state").cloned().unwrap_or(Value::Null);
    sight.reachable = state
        .get("reachable")
        .and_then(|item| item.as_bool())
        .unwrap_or(true);
    if state.get("on").and_then(|item| item.as_bool()).unwrap_or(false) {
        sight.power = "on".into();
    }
    if let Some(bri) = state.get("bri").and_then(json_u64) {
        sight.bright = ((bri.clamp(1, 254) * 100) / 254).clamp(1, 100) as u8;
        sight.support.push("set_bright".into());
    }
    if let Some(hue) = state.get("hue").and_then(json_u64) {
        sight.hue = ((hue.clamp(0, 65535) * 360) / 65535) as u16;
        sight.support.push("set_hsv".into());
        sight.support.push("set_rgb".into());
        sight.color_mode = 3;
    }
    if let Some(sat) = state.get("sat").and_then(json_u64) {
        sight.sat = ((sat.clamp(0, 254) * 100) / 254) as u8;
    }
    if let Some(ct) = state.get("ct").and_then(json_u64) {
        if ct > 0 {
            sight.ct = (1_000_000 / ct).clamp(1700, 6500) as u32;
            sight.support.push("set_ct_abx".into());
        }
    }
    if state.get("colormode").and_then(|item| item.as_str()) == Some("ct") {
        sight.color_mode = 2;
    }
    if sight.support.iter().any(|item| item == "set_hsv") {
        let (red, green, blue) = hsv_to_rgb(sight.hue, sight.sat, sight.bright.max(1));
        sight.rgb = pack_rgb(red, green, blue);
    }
    sight.support.push("set_power".into());
    sight.support.push("toggle".into());
    sight.support.push("set_name".into());
    sight.live = sight.reachable;
    sight
}

async fn hue_set(ip: &str, username: &str, light: &str, method: &str, params: &Value) -> Result<(), String> {
    let addr: Ipv4Addr = ip.parse().map_err(|_| "bad ip".to_string())?;
    if method == "set_name" {
        let name = param_str(params, 0).unwrap_or_default();
        let path = format!("/api/{username}/lights/{light}");
        let body = json!({"name": name}).to_string();
        http("PUT", addr, 80, &path, Some(body.as_bytes()), "application/json")
            .await
            .map_err(|_| "The Hue bridge rejected the name.".to_string())?;
        return Ok(());
    }
    let mut state = serde_json::Map::new();
    let tenths = (param_u64(params, params_len_index(method)).unwrap_or(0) / 100).min(6553);
    if tenths > 0 {
        state.insert("transitiontime".into(), json!(tenths));
    }
    match method {
        "set_power" => {
            state.insert("on".into(), json!(param_str(params, 0).as_deref() == Some("on")));
        }
        "toggle" => return Err("Toggle the Hue light from its power button.".into()),
        "set_bright" => {
            let bright = param_u64(params, 0).unwrap_or(100).clamp(1, 100);
            state.insert("on".into(), json!(true));
            state.insert("bri".into(), json!(((bright * 254) / 100).clamp(1, 254)));
        }
        "set_hsv" | "set_rgb" => {
            let (hue, sat) = if method == "set_hsv" {
                (
                    param_u64(params, 0).unwrap_or(0) % 360,
                    param_u64(params, 1).unwrap_or(100).clamp(0, 100),
                )
            } else {
                let rgb = param_u64(params, 0).unwrap_or(0) as u32;
                let (hue, sat) = rgb_to_hue_sat(rgb);
                (hue, sat)
            };
            state.insert("on".into(), json!(true));
            state.insert("hue".into(), json!((hue * 65535) / 360));
            state.insert("sat".into(), json!((sat * 254) / 100));
        }
        "set_ct_abx" => {
            let kelvin = param_u64(params, 0).unwrap_or(4000).clamp(2000, 6500);
            let mired = (1_000_000 / kelvin).clamp(153, 500);
            state.insert("on".into(), json!(true));
            state.insert("ct".into(), json!(mired));
        }
        _ => return Err("The Hue light cannot do that.".into()),
    }
    let path = format!("/api/{username}/lights/{light}/state");
    let body = Value::Object(state).to_string();
    http("PUT", addr, 80, &path, Some(body.as_bytes()), "application/json")
        .await
        .map_err(|_| "The Hue bridge rejected the change.".to_string())?;
    Ok(())
}

fn params_len_index(method: &str) -> usize {
    match method {
        "set_hsv" => 3,
        "set_power" | "set_bright" | "set_rgb" | "set_ct_abx" => 2,
        _ => 2,
    }
}

fn rgb_to_hue_sat(rgb: u32) -> (u64, u64) {
    let red = ((rgb >> 16) & 255) as f32 / 255.0;
    let green = ((rgb >> 8) & 255) as f32 / 255.0;
    let blue = (rgb & 255) as f32 / 255.0;
    let max = red.max(green).max(blue);
    let min = red.min(green).min(blue);
    let delta = max - min;
    if delta < 0.0001 {
        return (0, 0);
    }
    let hue = if (max - red).abs() < 0.0001 {
        60.0 * (((green - blue) / delta) % 6.0)
    } else if (max - green).abs() < 0.0001 {
        60.0 * (((blue - red) / delta) + 2.0)
    } else {
        60.0 * (((red - green) / delta) + 4.0)
    };
    let hue = if hue < 0.0 { hue + 360.0 } else { hue };
    let sat = if max <= 0.0 { 0.0 } else { delta / max };
    (hue.round() as u64, (sat * 100.0).round() as u64)
}

pub fn kasa_encrypt(plain: &str) -> Vec<u8> {
    let mut key = 171u8;
    let mut out = Vec::with_capacity(plain.len());
    for byte in plain.bytes() {
        key ^= byte;
        out.push(key);
    }
    out
}

pub fn kasa_decrypt(data: &[u8]) -> String {
    let mut key = 171u8;
    let mut out = Vec::with_capacity(data.len());
    for &byte in data {
        out.push(key ^ byte);
        key = byte;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn kasa_from_datagram(ip: Ipv4Addr, packet: &[u8]) -> Option<Sighting> {
    let text = kasa_decrypt(packet);
    let value: Value = serde_json::from_str(text.trim_start_matches('\u{0}')).ok()?;
    sight_from_kasa(ip, &value)
}

async fn kasa_query(ip: Ipv4Addr) -> Result<Sighting, String> {
    let payload = r#"{"system":{"get_sysinfo":null}}"#;
    let value = match kasa_tcp(ip, payload).await {
        Ok(value) => value,
        Err(_) => kasa_udp(ip, payload).await?,
    };
    sight_from_kasa(ip, &value).ok_or_else(|| "That reply was not a Kasa device.".to_string())
}

async fn kasa_set(ip: Ipv4Addr, target: &Target, method: &str, params: &Value) -> Result<(), String> {
    let color = target.support.iter().any(|item| item == "set_hsv" || item == "set_rgb");
    let temp = target.support.iter().any(|item| item == "set_ct_abx");
    let dim = target.support.iter().any(|item| item == "set_bright");
    let payload = if color || temp {
        kasa_bulb_payload(method, params)
    } else if dim && target.kind == "light" {
        kasa_dimmer_payload(method, params)
    } else {
        kasa_plug_payload(method, params)
    };
    let Some(payload) = payload else {
        return Err("That Kasa device cannot do this.".into());
    };
    let value = match kasa_tcp(ip, &payload).await {
        Ok(value) => value,
        Err(_) => kasa_udp(ip, &payload).await?,
    };
    if let Some(code) = first_err(&value) {
        if code != 0 {
            return Err("The Kasa device rejected the change.".into());
        }
    }
    Ok(())
}

fn kasa_plug_payload(method: &str, params: &Value) -> Option<String> {
    match method {
        "set_power" => Some(
            json!({"system":{"set_relay_state":{"state": on_flag(params)}}}).to_string(),
        ),
        "toggle" => None,
        "set_name" => param_str(params, 0)
            .map(|name| json!({"system":{"set_dev_alias":{"alias": name}}}).to_string()),
        _ => None,
    }
}

fn kasa_dimmer_payload(method: &str, params: &Value) -> Option<String> {
    match method {
        "set_power" => Some(
            json!({"smartlife.iot.dimmer":{"set_switch_state":{"state": on_flag(params)}}}).to_string(),
        ),
        "set_bright" => Some(
            json!({"smartlife.iot.dimmer":{"set_brightness":{"brightness": param_u64(params, 0).unwrap_or(100).clamp(1, 100)}}})
                .to_string(),
        ),
        "set_name" => kasa_plug_payload(method, params),
        _ => None,
    }
}

fn kasa_bulb_payload(method: &str, params: &Value) -> Option<String> {
    let period = effect_ms(params, method).min(10_000);
    let mut light = serde_json::Map::new();
    light.insert("ignore_default".into(), json!(1));
    light.insert("transition_period".into(), json!(period));
    match method {
        "set_power" => {
            light.insert("on_off".into(), json!(on_flag(params)));
        }
        "set_bright" => {
            light.insert("on_off".into(), json!(1));
            light.insert(
                "brightness".into(),
                json!(param_u64(params, 0).unwrap_or(100).clamp(1, 100)),
            );
        }
        "set_hsv" => {
            light.insert("on_off".into(), json!(1));
            light.insert("hue".into(), json!(param_u64(params, 0).unwrap_or(0) % 360));
            light.insert(
                "saturation".into(),
                json!(param_u64(params, 1).unwrap_or(100).clamp(0, 100)),
            );
            light.insert("color_temp".into(), json!(0));
        }
        "set_rgb" => {
            let (hue, sat) = rgb_to_hue_sat(param_u64(params, 0).unwrap_or(0) as u32);
            light.insert("on_off".into(), json!(1));
            light.insert("hue".into(), json!(hue));
            light.insert("saturation".into(), json!(sat));
            light.insert("color_temp".into(), json!(0));
        }
        "set_ct_abx" => {
            light.insert("on_off".into(), json!(1));
            light.insert(
                "color_temp".into(),
                json!(param_u64(params, 0).unwrap_or(4000).clamp(1700, 6500)),
            );
        }
        "set_name" => return kasa_plug_payload(method, params),
        _ => return None,
    }
    Some(
        json!({"smartlife.iot.smartbulb.lightingservice":{"transition_light_state": Value::Object(light)}})
            .to_string(),
    )
}

fn sight_from_kasa(ip: Ipv4Addr, root: &Value) -> Option<Sighting> {
    let info = root.pointer("/system/get_sysinfo")?;
    let model = info.get("model").and_then(|item| item.as_str()).unwrap_or("");
    let mic = info.get("mic_type").and_then(|item| item.as_str()).unwrap_or("");
    let device_id = info
        .get("deviceId")
        .and_then(|item| item.as_str())
        .unwrap_or("");
    if device_id.is_empty() && model.is_empty() {
        return None;
    }
    let id = if device_id.is_empty() {
        format!("kasa:{}", mac_key(info.get("mac").and_then(|item| item.as_str()).unwrap_or(&ip.to_string())))
    } else {
        format!("kasa:{device_id}")
    };
    let bulb = info.get("light_state").is_some()
        || mic.contains("BULB")
        || model.starts_with("KL")
        || model.starts_with("LB");
    let dimmer = !bulb && (info.get("brightness").is_some() || mic.contains("DIMMER"));
    let kind = if bulb || dimmer { "light" } else { "plug" };
    let mut sight = Sighting::blank(&id, &ip.to_string(), 9999, "kasa", kind);
    sight.model = model.to_string();
    sight.fw_ver = info
        .get("sw_ver")
        .and_then(|item| item.as_str())
        .unwrap_or("")
        .to_string();
    sight.name = info
        .get("alias")
        .and_then(|item| item.as_str())
        .unwrap_or("")
        .to_string();
    sight.support = vec!["set_power".into(), "set_name".into()];
    if bulb {
        let light = info.get("light_state").unwrap_or(info);
        let on = light.get("on_off").and_then(json_u64).unwrap_or(0) == 1;
        sight.power = if on { "on" } else { "off" }.into();
        if let Some(bright) = light.get("brightness").and_then(json_u64) {
            sight.bright = bright.clamp(1, 100) as u8;
            sight.support.push("set_bright".into());
        }
        let color = info.get("is_color").and_then(json_u64).unwrap_or(0) == 1
            || light.get("hue").is_some();
        let variable = info
            .get("is_variable_color_temp")
            .and_then(json_u64)
            .unwrap_or(0)
            == 1
            || light.get("color_temp").is_some();
        if color {
            sight.hue = light.get("hue").and_then(json_u64).unwrap_or(0).clamp(0, 359) as u16;
            sight.sat = light.get("saturation").and_then(json_u64).unwrap_or(0).clamp(0, 100) as u8;
            sight.support.push("set_hsv".into());
            sight.support.push("set_rgb".into());
            sight.color_mode = 3;
            let (red, green, blue) = hsv_to_rgb(sight.hue, sight.sat, sight.bright.max(1));
            sight.rgb = pack_rgb(red, green, blue);
        }
        if variable {
            if let Some(ct) = light.get("color_temp").and_then(json_u64) {
                if ct > 0 {
                    sight.ct = ct.clamp(1700, 6500) as u32;
                }
            }
            sight.support.push("set_ct_abx".into());
        }
    } else {
        let on = info.get("relay_state").and_then(json_u64).unwrap_or(0) == 1;
        sight.power = if on { "on" } else { "off" }.into();
        if dimmer {
            if let Some(bright) = info.get("brightness").and_then(json_u64) {
                sight.bright = bright.clamp(1, 100) as u8;
            }
            sight.support.push("set_bright".into());
        }
    }
    sight.live = true;
    Some(sight)
}

async fn kasa_tcp(ip: Ipv4Addr, payload: &str) -> Result<Value, String> {
    let addr = SocketAddr::new(IpAddr::V4(ip), 9999);
    let mut stream = timeout(IO, TcpStream::connect(addr))
        .await
        .map_err(|_| "timed out".to_string())?
        .map_err(|_| "connection refused".to_string())?;
    let enc = kasa_encrypt(payload);
    let mut frame = (enc.len() as u32).to_be_bytes().to_vec();
    frame.extend(enc);
    stream
        .write_all(&frame)
        .await
        .map_err(|_| "write failed".to_string())?;
    let mut len_buf = [0u8; 4];
    timeout(IO, stream.read_exact(&mut len_buf))
        .await
        .map_err(|_| "timed out".to_string())?
        .map_err(|_| "read failed".to_string())?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > 1_000_000 {
        return Err("bad length".into());
    }
    let mut body = vec![0u8; len];
    timeout(IO, stream.read_exact(&mut body))
        .await
        .map_err(|_| "timed out".to_string())?
        .map_err(|_| "read failed".to_string())?;
    let text = kasa_decrypt(&body);
    serde_json::from_str(text.trim()).map_err(|_| "The Kasa reply was not JSON.".to_string())
}

async fn kasa_udp(ip: Ipv4Addr, payload: &str) -> Result<Value, String> {
    let sock = UdpSocket::bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0)))
        .await
        .map_err(|_| "Could not open a socket.".to_string())?;
    let packet = kasa_encrypt(payload);
    sock.send_to(&packet, SocketAddr::from((ip, 9999)))
        .await
        .map_err(|_| "Could not reach the Kasa device.".to_string())?;
    let mut buf = [0u8; 8192];
    let (size, _) = timeout(IO, sock.recv_from(&mut buf))
        .await
        .map_err(|_| "The Kasa device did not answer.".to_string())?
        .map_err(|_| "read failed".to_string())?;
    let text = kasa_decrypt(&buf[..size]);
    serde_json::from_str(text.trim()).map_err(|_| "The Kasa reply was not JSON.".to_string())
}

fn first_err(value: &Value) -> Option<i64> {
    match value {
        Value::Object(map) => {
            if let Some(code) = map.get("err_code").and_then(|item| item.as_i64()) {
                return Some(code);
            }
            for child in map.values() {
                if let Some(code) = first_err(child) {
                    return Some(code);
                }
            }
            None
        }
        Value::Array(items) => items.iter().find_map(first_err),
        _ => None,
    }
}

pub async fn shelly_devices(ip: Ipv4Addr, port: u16) -> Result<Vec<Sighting>, String> {
    shelly_read(ip, if port == 0 { 80 } else { port }).await
}

pub async fn tasmota_devices(ip: Ipv4Addr, port: u16) -> Result<Vec<Sighting>, String> {
    tasmota_read(ip, if port == 0 { 80 } else { port }).await
}

async fn shelly_read(ip: Ipv4Addr, port: u16) -> Result<Vec<Sighting>, String> {
    let port = if port == 0 { 80 } else { port };
    match http("GET", ip, port, "/shelly", None, "").await {
        Ok(body) => shelly_gen1(ip, port, &body).await,
        Err(err) if err == "locked" => Ok(vec![locked_sight(
            &format!("shelly:{}", ip.to_string().replace('.', "")),
            &ip.to_string(),
            port,
            "shelly",
            "Shelly",
        )]),
        Err(_) => shelly_gen2(ip, port).await,
    }
}

async fn shelly_gen1(ip: Ipv4Addr, port: u16, about: &str) -> Result<Vec<Sighting>, String> {
    let info: Value = serde_json::from_str(about).map_err(|_| "not shelly".to_string())?;
    if info.get("type").is_none() && info.get("mac").is_none() {
        return Err("not shelly".into());
    }
    if info.get("auth").and_then(|item| item.as_bool()) == Some(true) {
        let mac = mac_key(info.get("mac").and_then(|item| item.as_str()).unwrap_or(""));
        return Ok(vec![locked_sight(
            &format!("shelly:{mac}"),
            &ip.to_string(),
            port,
            "shelly",
            info.get("type").and_then(|item| item.as_str()).unwrap_or("Shelly"),
        )]);
    }
    let mac = mac_key(info.get("mac").and_then(|item| item.as_str()).unwrap_or(&ip.to_string()));
    let model = info.get("type").and_then(|item| item.as_str()).unwrap_or("").to_string();
    let fw = info.get("fw").and_then(|item| item.as_str()).unwrap_or("").to_string();
    let settings = http("GET", ip, port, "/settings", None, "")
        .await
        .ok()
        .and_then(|body| serde_json::from_str::<Value>(&body).ok());
    let name = settings
        .as_ref()
        .and_then(|value| value.get("name").or_else(|| value.get("device")).and_then(|item| item.get("hostname").or(Some(item))))
        .and_then(|item| item.as_str())
        .unwrap_or("")
        .to_string();
    let name = if name.is_empty() {
        settings
            .as_ref()
            .and_then(|value| value.get("name"))
            .and_then(|item| item.as_str())
            .unwrap_or("")
            .to_string()
    } else {
        name
    };
    let status: Value = serde_json::from_str(
        &http("GET", ip, port, "/status", None, "")
            .await
            .map_err(|_| "The Shelly did not report status.".to_string())?,
    )
    .map_err(|_| "The Shelly status was unreadable.".to_string())?;
    let mut found = Vec::new();
    if let Some(relays) = status.get("relays").and_then(|item| item.as_array()) {
        for (index, relay) in relays.iter().enumerate() {
            let mut sight = Sighting::blank(
                &format!("shelly:{mac}:switch:{index}"),
                &ip.to_string(),
                port,
                "shelly",
                "plug",
            );
            sight.model = model.clone();
            sight.fw_ver = fw.clone();
            sight.name = channel_name(&name, "switch", index, relays.len());
            sight.power = if relay.get("ison").and_then(|item| item.as_bool()).unwrap_or(false) {
                "on"
            } else {
                "off"
            }
            .into();
            sight.support = vec!["set_power".into(), "toggle".into()];
            sight.live = true;
            found.push(sight);
        }
    }
    if let Some(lights) = status.get("lights").and_then(|item| item.as_array()) {
        for (index, light) in lights.iter().enumerate() {
            let mut sight = Sighting::blank(
                &format!("shelly:{mac}:light:{index}"),
                &ip.to_string(),
                port,
                "shelly",
                "light",
            );
            sight.model = model.clone();
            sight.fw_ver = fw.clone();
            sight.name = channel_name(&name, "light", index, lights.len());
            sight.power = if light.get("ison").and_then(|item| item.as_bool()).unwrap_or(false) {
                "on"
            } else {
                "off"
            }
            .into();
            sight.support = vec!["set_power".into(), "toggle".into(), "set_bright".into()];
            if let Some(bright) = light.get("brightness").or_else(|| light.get("gain")).and_then(json_u64) {
                sight.bright = bright.clamp(0, 100) as u8;
            }
            if light.get("red").is_some() {
                let red = light.get("red").and_then(json_u64).unwrap_or(0) as u8;
                let green = light.get("green").and_then(json_u64).unwrap_or(0) as u8;
                let blue = light.get("blue").and_then(json_u64).unwrap_or(0) as u8;
                sight.rgb = pack_rgb(red, green, blue);
                sight.support.push("set_rgb".into());
                sight.color_mode = 1;
            }
            sight.live = true;
            found.push(sight);
        }
    }
    if found.is_empty() {
        return Err("The Shelly has nothing to switch.".into());
    }
    Ok(found)
}

async fn shelly_gen2(ip: Ipv4Addr, port: u16) -> Result<Vec<Sighting>, String> {
    let info = shelly_rpc(ip, port, "Shelly.GetDeviceInfo", json!({})).await?;
    let result = info.get("result").ok_or_else(|| "not shelly".to_string())?;
    if result.get("mac").is_none() && result.get("id").is_none() {
        return Err("not shelly".into());
    }
    if result.get("auth_en").and_then(|item| item.as_bool()) == Some(true) {
        let mac = mac_key(result.get("mac").and_then(|item| item.as_str()).unwrap_or(""));
        return Ok(vec![locked_sight(
            &format!("shelly:{mac}"),
            &ip.to_string(),
            port,
            "shelly",
            result.get("model").and_then(|item| item.as_str()).unwrap_or("Shelly"),
        )]);
    }
    let mac = mac_key(result.get("mac").and_then(|item| item.as_str()).unwrap_or(&ip.to_string()));
    let model = result.get("model").and_then(|item| item.as_str()).unwrap_or("").to_string();
    let fw = result.get("ver").and_then(|item| item.as_str()).unwrap_or("").to_string();
    let name = result.get("name").and_then(|item| item.as_str()).unwrap_or("").to_string();
    let status = shelly_rpc(ip, port, "Shelly.GetStatus", json!({})).await?;
    let result = status.get("result").cloned().unwrap_or(Value::Null);
    let mut found = Vec::new();
    let Some(map) = result.as_object() else {
        return Err("The Shelly status was empty.".into());
    };
    for (key, value) in map {
        let Some((kind, index)) = shelly_component(key) else {
            continue;
        };
        let device_kind = if kind == "switch" { "plug" } else { "light" };
        let mut sight = Sighting::blank(
            &format!("shelly:{mac}:{kind}:{index}"),
            &ip.to_string(),
            port,
            "shelly",
            device_kind,
        );
        sight.model = model.clone();
        sight.fw_ver = fw.clone();
        sight.name = if name.is_empty() {
            String::new()
        } else {
            name.clone()
        };
        let on = value
            .get("output")
            .and_then(|item| item.as_bool())
            .unwrap_or(false);
        sight.power = if on { "on" } else { "off" }.into();
        sight.support = vec!["set_power".into(), "toggle".into()];
        if let Some(bright) = value.get("brightness").and_then(json_u64) {
            sight.bright = bright.clamp(0, 100) as u8;
            sight.support.push("set_bright".into());
        }
        if let Some(rgb) = value.get("rgb").and_then(|item| item.as_array()) {
            let red = rgb.first().and_then(json_u64).unwrap_or(0) as u8;
            let green = rgb.get(1).and_then(json_u64).unwrap_or(0) as u8;
            let blue = rgb.get(2).and_then(json_u64).unwrap_or(0) as u8;
            sight.rgb = pack_rgb(red, green, blue);
            sight.support.push("set_rgb".into());
            sight.color_mode = 1;
        }
        sight.live = true;
        found.push(sight);
    }
    if found.is_empty() {
        return Err("The Shelly has nothing to switch.".into());
    }
    Ok(found)
}

fn shelly_component(key: &str) -> Option<(&str, u8)> {
    let (kind, index) = key.split_once(':')?;
    if !matches!(kind, "switch" | "light" | "rgb" | "rgbw") {
        return None;
    }
    Some((kind, index.parse().ok()?))
}

fn channel_name(name: &str, kind: &str, index: usize, total: usize) -> String {
    if name.is_empty() {
        return String::new();
    }
    if total <= 1 {
        return name.to_string();
    }
    format!("{name} {kind} {}", index + 1)
}

async fn shelly_set(ip: Ipv4Addr, target: &Target, method: &str, params: &Value) -> Result<(), String> {
    let (kind, index) = target
        .id
        .strip_prefix("shelly:")
        .and_then(|rest| {
            let mut parts = rest.split(':');
            let _mac = parts.next()?;
            let kind = parts.next()?;
            let index: u8 = parts.next()?.parse().ok()?;
            Some((kind.to_string(), index))
        })
        .ok_or_else(|| "That Shelly channel id is not usable.".to_string())?;
    if kind == "switch" || target.port != 0 && method == "set_name" {
        // Gen1 uses query strings. Gen2 uses RPC. Try gen1 first when the id says switch/light.
    }
    let gen1 = shelly_gen1_set(ip, target.port, &kind, index, method, params).await;
    if gen1.is_ok() {
        return Ok(());
    }
    shelly_gen2_set(ip, target.port, &kind, index, method, params).await
}

async fn shelly_gen1_set(
    ip: Ipv4Addr,
    port: u16,
    kind: &str,
    index: u8,
    method: &str,
    params: &Value,
) -> Result<(), String> {
    let path = match (kind, method) {
        ("switch", "set_power") => format!(
            "/relay/{index}?turn={}",
            if on_flag(params) == 1 { "on" } else { "off" }
        ),
        ("switch", "toggle") => format!("/relay/{index}?turn=toggle"),
        ("light", "set_power") => format!(
            "/light/{index}?turn={}",
            if on_flag(params) == 1 { "on" } else { "off" }
        ),
        ("light", "toggle") => format!("/light/{index}?turn=toggle"),
        ("light", "set_bright") => format!(
            "/light/{index}?turn=on&brightness={}",
            param_u64(params, 0).unwrap_or(100).clamp(1, 100)
        ),
        ("light", "set_rgb") => {
            let rgb = param_u64(params, 0).unwrap_or(0) as u32;
            format!(
                "/color/{index}?turn=on&red={}&green={}&blue={}",
                (rgb >> 16) & 255,
                (rgb >> 8) & 255,
                rgb & 255
            )
        }
        _ => return Err("skip".into()),
    };
    http("GET", ip, if port == 0 { 80 } else { port }, &path, None, "")
        .await
        .map(|_| ())
        .map_err(|_| "The Shelly rejected the change.".to_string())
}

async fn shelly_gen2_set(
    ip: Ipv4Addr,
    port: u16,
    kind: &str,
    index: u8,
    method: &str,
    params: &Value,
) -> Result<(), String> {
    let (rpc, body) = match (kind, method) {
        ("switch", "set_power") => (
            "Switch.Set",
            json!({"id": index, "on": on_flag(params) == 1}),
        ),
        ("switch", "toggle") => ("Switch.Toggle", json!({"id": index})),
        ("light" | "rgb" | "rgbw", "set_power") => (
            if kind == "switch" { "Switch.Set" } else { "Light.Set" },
            json!({"id": index, "on": on_flag(params) == 1}),
        ),
        ("light" | "rgb" | "rgbw", "set_bright") => (
            "Light.Set",
            json!({"id": index, "on": true, "brightness": param_u64(params, 0).unwrap_or(100).clamp(1, 100)}),
        ),
        ("light" | "rgb" | "rgbw", "set_rgb") => {
            let rgb = param_u64(params, 0).unwrap_or(0);
            (
                "Light.Set",
                json!({"id": index, "on": true, "rgb": [(rgb >> 16) & 255, (rgb >> 8) & 255, rgb & 255]}),
            )
        }
        ("light" | "rgb" | "rgbw", "toggle") => ("Light.Toggle", json!({"id": index})),
        _ => return Err("The Shelly cannot do that.".into()),
    };
    let value = shelly_rpc(ip, port, rpc, body).await?;
    if value.get("error").is_some() {
        return Err("The Shelly rejected the change.".into());
    }
    Ok(())
}

async fn shelly_rpc(ip: Ipv4Addr, port: u16, method: &str, params: Value) -> Result<Value, String> {
    let body = json!({"id": 1, "src": "hearth", "method": method, "params": params}).to_string();
    let text = http(
        "POST",
        ip,
        if port == 0 { 80 } else { port },
        "/rpc",
        Some(body.as_bytes()),
        "application/json",
    )
    .await?;
    serde_json::from_str(&text).map_err(|_| "The Shelly reply was unreadable.".to_string())
}

async fn wemo_state(ip: Ipv4Addr, port: u16, id: &str, _name: &str) -> Result<Sighting, String> {
    let body = wemo_soap("GetBinaryState", "");
    let text = wemo_post(ip, port, &body, "GetBinaryState").await?;
    let state = xml_text(&text, "BinaryState").unwrap_or_else(|| "0".into());
    let mut sight = Sighting::blank(id, &ip.to_string(), port, "wemo", "plug");
    sight.power = if state.trim() == "1" { "on" } else { "off" }.into();
    sight.support = vec!["set_power".into(), "toggle".into()];
    sight.model = "switch".into();
    sight.live = true;
    Ok(sight)
}

pub async fn wemo_describe(ip: Ipv4Addr, port: u16, serial: &str) -> Result<Sighting, String> {
    let xml = http("GET", ip, port, "/setup.xml", None, "")
        .await
        .unwrap_or_default();
    let name = xml_text(&xml, "friendlyName").unwrap_or_default();
    let model = xml_text(&xml, "modelName").unwrap_or_else(|| "switch".into());
    let mut sight = wemo_state(ip, port, &format!("wemo:{serial}"), &name).await?;
    if !name.is_empty() {
        sight.name = name;
    }
    sight.model = model;
    sight.fw_ver = xml_text(&xml, "firmwareVersion").unwrap_or_default();
    Ok(sight)
}

async fn wemo_set(ip: Ipv4Addr, port: u16, method: &str, params: &Value) -> Result<(), String> {
    let on = match method {
        "set_power" => on_flag(params) == 1,
        "toggle" => {
            let current = wemo_state(ip, port, "temp", "").await?;
            current.power != "on"
        }
        _ => return Err("The Wemo cannot do that.".into()),
    };
    let inner = format!("<BinaryState>{}</BinaryState>", if on { 1 } else { 0 });
    let body = wemo_soap("SetBinaryState", &inner);
    wemo_post(ip, port, &body, "SetBinaryState").await.map(|_| ())
}

fn wemo_soap(action: &str, inner: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/" s:encodingStyle="http://schemas.xmlsoap.org/soap/encoding/"><s:Body>
<u:{action} xmlns:u="urn:Belkin:service:basicevent:1">{inner}</u:{action}>
</s:Body></s:Envelope>"#
    )
}

async fn wemo_post(ip: Ipv4Addr, port: u16, body: &str, action: &str) -> Result<String, String> {
    let addr = SocketAddr::new(IpAddr::V4(ip), port);
    let mut stream = timeout(IO, TcpStream::connect(addr))
        .await
        .map_err(|_| "The Wemo did not answer.".to_string())?
        .map_err(|_| "The Wemo refused the connection.".to_string())?;
    let soap = format!("\"urn:Belkin:service:basicevent:1#{action}\"");
    let head = format!(
        "POST /upnp/control/basicevent1 HTTP/1.0\r\nHost: {ip}:{port}\r\nContent-Type: text/xml; charset=\"utf-8\"\r\nSOAPACTION: {soap}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream
        .write_all(head.as_bytes())
        .await
        .map_err(|_| "write failed".to_string())?;
    stream
        .write_all(body.as_bytes())
        .await
        .map_err(|_| "write failed".to_string())?;
    let mut buf = Vec::new();
    timeout(IO, stream.read_to_end(&mut buf))
        .await
        .map_err(|_| "The Wemo did not answer.".to_string())?
        .map_err(|_| "read failed".to_string())?;
    let text = String::from_utf8_lossy(&buf).into_owned();
    if !text.contains("200") && !text.contains("BinaryState") {
        return Err("The Wemo rejected the change.".into());
    }
    Ok(text)
}

async fn wled_state(ip: Ipv4Addr, port: u16) -> Result<Sighting, String> {
    let port = if port == 0 { 80 } else { port };
    let info: Value = serde_json::from_str(
        &http("GET", ip, port, "/json/info", None, "").await?,
    )
    .map_err(|_| "not wled".to_string())?;
    let brand = info.get("brand").and_then(|item| item.as_str()).unwrap_or("");
    let product = info.get("product").and_then(|item| item.as_str()).unwrap_or("");
    if brand != "WLED" && info.get("ver").is_none() && product != "FOSS" {
        return Err("not wled".into());
    }
    let mac = mac_key(info.get("mac").and_then(|item| item.as_str()).unwrap_or(&ip.to_string()));
    let state: Value = serde_json::from_str(&http("GET", ip, port, "/json/state", None, "").await?)
        .unwrap_or(Value::Null);
    let mut sight = Sighting::blank(&format!("wled:{mac}"), &ip.to_string(), port, "wled", "light");
    sight.name = info.get("name").and_then(|item| item.as_str()).unwrap_or("").to_string();
    sight.model = if product.is_empty() { "WLED".into() } else { product.to_string() };
    sight.fw_ver = info.get("ver").and_then(|item| item.as_str()).unwrap_or("").to_string();
    sight.power = if state.get("on").and_then(|item| item.as_bool()).unwrap_or(false) {
        "on"
    } else {
        "off"
    }
    .into();
    if let Some(bri) = state.get("bri").and_then(json_u64) {
        sight.bright = ((bri.clamp(0, 255) * 100) / 255).clamp(1, 100) as u8;
    }
    if let Some(color) = state.pointer("/seg/0/col/0").and_then(|item| item.as_array()) {
        let red = color.first().and_then(json_u64).unwrap_or(0) as u8;
        let green = color.get(1).and_then(json_u64).unwrap_or(0) as u8;
        let blue = color.get(2).and_then(json_u64).unwrap_or(0) as u8;
        sight.rgb = pack_rgb(red, green, blue);
        sight.color_mode = 1;
    }
    sight.support = vec![
        "set_power".into(),
        "toggle".into(),
        "set_bright".into(),
        "set_rgb".into(),
        "set_hsv".into(),
    ];
    sight.live = true;
    Ok(sight)
}

async fn wled_set(ip: Ipv4Addr, port: u16, method: &str, params: &Value) -> Result<(), String> {
    let body = match method {
        "set_power" => json!({"on": on_flag(params) == 1, "tt": effect_ms(params, method) / 100}),
        "toggle" => json!({"tt": 0}),
        "set_bright" => json!({
            "on": true,
            "bri": (param_u64(params, 0).unwrap_or(100).clamp(1, 100) * 255) / 100,
        }),
        "set_rgb" | "set_hsv" => {
            let rgb = if method == "set_rgb" {
                param_u64(params, 0).unwrap_or(0) as u32
            } else {
                let hue = (param_u64(params, 0).unwrap_or(0) % 360) as u16;
                let sat = param_u64(params, 1).unwrap_or(100).clamp(0, 100) as u8;
                let (red, green, blue) = hsv_to_rgb(hue, sat, 100);
                pack_rgb(red, green, blue)
            };
            json!({
                "on": true,
                "seg": [{"col": [[(rgb >> 16) & 255, (rgb >> 8) & 255, rgb & 255]]}]
            })
        }
        _ => return Err("WLED cannot do that.".into()),
    };
    if method == "toggle" {
        let current = wled_state(ip, port).await?;
        let body = json!({"on": current.power != "on"});
        let text = body.to_string();
        return http(
            "POST",
            ip,
            if port == 0 { 80 } else { port },
            "/json/state",
            Some(text.as_bytes()),
            "application/json",
        )
        .await
        .map(|_| ());
    }
    let text = body.to_string();
    http(
        "POST",
        ip,
        if port == 0 { 80 } else { port },
        "/json/state",
        Some(text.as_bytes()),
        "application/json",
    )
    .await
    .map(|_| ())
    .map_err(|_| "WLED rejected the change.".to_string())
}

async fn tasmota_read(ip: Ipv4Addr, port: u16) -> Result<Vec<Sighting>, String> {
    let port = if port == 0 { 80 } else { port };
    let body = match http("GET", ip, port, "/cm?cmnd=Status%200", None, "").await {
        Ok(body) => body,
        Err(err) if err == "locked" => {
            return Ok(vec![locked_sight(
                &format!("tasmota:{}", ip.to_string().replace('.', "")),
                &ip.to_string(),
                port,
                "tasmota",
                "Tasmota",
            )]);
        }
        Err(err) => return Err(err),
    };
    let value: Value = serde_json::from_str(&body).map_err(|_| "not tasmota".to_string())?;
    if value.get("Status").is_none() && value.get("StatusSTS").is_none() {
        return Err("not tasmota".into());
    }
    let mac = mac_key(
        value
            .pointer("/StatusNET/Mac")
            .and_then(|item| item.as_str())
            .unwrap_or(&ip.to_string()),
    );
    let fw = value
        .pointer("/StatusFWR/Version")
        .and_then(|item| item.as_str())
        .unwrap_or("")
        .to_string();
    let friendly = value
        .pointer("/Status/FriendlyName")
        .and_then(|item| item.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(|text| text.to_string()))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let module = value
        .pointer("/Status/Module")
        .or_else(|| value.pointer("/Status/DeviceName"))
        .and_then(|item| item.as_str())
        .unwrap_or("Tasmota")
        .to_string();
    let sts = value.get("StatusSTS").cloned().unwrap_or(Value::Null);
    let mut found = Vec::new();
    let powers = tasmota_powers(&sts);
    if powers.is_empty() {
        return Err("Tasmota reported no outputs.".into());
    }
    let dimmer = sts.get("Dimmer").and_then(json_u64);
    for (index, on) in powers {
        let mut sight = Sighting::blank(
            &format!("tasmota:{mac}:{index}"),
            &ip.to_string(),
            port,
            "tasmota",
            if dimmer.is_some() { "light" } else { "plug" },
        );
        sight.model = module.clone();
        sight.fw_ver = fw.clone();
        sight.name = friendly.get(index.saturating_sub(1) as usize).cloned().unwrap_or_default();
        sight.power = if on { "on" } else { "off" }.into();
        sight.support = vec!["set_power".into(), "toggle".into(), "set_name".into()];
        if let Some(bright) = dimmer {
            sight.bright = bright.clamp(0, 100) as u8;
            sight.support.push("set_bright".into());
            sight.kind = "light".into();
        }
        if sts.get("HSBColor").is_some() || sts.get("Color").is_some() {
            sight.support.push("set_hsv".into());
            sight.support.push("set_rgb".into());
            sight.kind = "light".into();
        }
        if sts.get("CT").is_some() {
            if let Some(ct) = sts.get("CT").and_then(json_u64) {
                if ct > 0 {
                    sight.ct = (1_000_000 / ct).clamp(1700, 6500) as u32;
                }
            }
            sight.support.push("set_ct_abx".into());
        }
        sight.live = true;
        found.push(sight);
    }
    Ok(found)
}

fn tasmota_powers(sts: &Value) -> Vec<(u8, bool)> {
    let mut found = Vec::new();
    if let Some(map) = sts.as_object() {
        for index in 1..=8 {
            let key = if index == 1 && map.contains_key("POWER") {
                "POWER"
            } else {
                // owned string needed
                ""
            };
            if key == "POWER" {
                if let Some(text) = map.get("POWER").and_then(|item| item.as_str()) {
                    found.push((1, text.eq_ignore_ascii_case("ON")));
                }
            }
            let numbered = format!("POWER{index}");
            if let Some(text) = map.get(&numbered).and_then(|item| item.as_str()) {
                if !(index == 1 && found.iter().any(|(n, _)| *n == 1)) {
                    found.push((index, text.eq_ignore_ascii_case("ON")));
                }
            }
        }
    }
    found.sort_by_key(|(index, _)| *index);
    found.dedup_by_key(|(index, _)| *index);
    found
}

async fn tasmota_set(ip: Ipv4Addr, target: &Target, method: &str, params: &Value) -> Result<(), String> {
    let index = target
        .id
        .rsplit(':')
        .next()
        .and_then(|text| text.parse::<u8>().ok())
        .unwrap_or(1);
    let power = if index == 1 { "Power" } else { "Power" };
    let command = match method {
        "set_power" => format!(
            "{power}{index} {}",
            if on_flag(params) == 1 { "On" } else { "Off" }
        ),
        "toggle" => format!("{power}{index} Toggle"),
        "set_bright" => format!("Dimmer {}", param_u64(params, 0).unwrap_or(100).clamp(1, 100)),
        "set_hsv" => format!(
            "HSBColor {},{},{}",
            param_u64(params, 0).unwrap_or(0) % 360,
            param_u64(params, 1).unwrap_or(100).clamp(0, 100),
            target.bright.max(1)
        ),
        "set_rgb" => {
            let rgb = param_u64(params, 0).unwrap_or(0);
            format!("Color {:06X}", rgb & 0xFF_FFFF)
        }
        "set_ct_abx" => {
            let kelvin = param_u64(params, 0).unwrap_or(4000).clamp(2000, 6500);
            format!("CT {}", (1_000_000 / kelvin).clamp(153, 500))
        }
        "set_name" => format!(
            "FriendlyName{index} {}",
            param_str(params, 0).unwrap_or_default()
        ),
        _ => return Err("Tasmota cannot do that.".into()),
    };
    let path = format!("/cm?cmnd={}", url_encode(&command));
    http("GET", ip, if target.port == 0 { 80 } else { target.port }, &path, None, "")
        .await
        .map(|_| ())
        .map_err(|_| "Tasmota rejected the change.".to_string())
}

fn url_encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            b' ' => out.push_str("%20"),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

pub fn wiz_registration(phone_ip: Ipv4Addr) -> Vec<u8> {
    format!(
        r#"{{"method":"registration","params":{{"phoneMac":"000000000000","register":false,"phoneIp":"{phone_ip}","id":1}}}}"#
    )
    .into_bytes()
}

async fn wiz_pilot(ip: Ipv4Addr) -> Result<Sighting, String> {
    let value = wiz_rpc(ip, json!({"method":"getPilot","params":{}})).await?;
    let result = value.get("result").ok_or_else(|| "not wiz".to_string())?;
    if value.get("error").is_some() {
        return Err("not wiz".into());
    }
    let mac = mac_key(result.get("mac").and_then(|item| item.as_str()).unwrap_or(&ip.to_string()));
    let mut sight = Sighting::blank(&format!("wiz:{mac}"), &ip.to_string(), 38899, "wiz", "light");
    sight.model = "WiZ".into();
    sight.power = if result.get("state").and_then(|item| item.as_bool()).unwrap_or(false) {
        "on"
    } else {
        "off"
    }
    .into();
    sight.support = vec!["set_power".into(), "toggle".into()];
    if let Some(dim) = result.get("dimming").and_then(json_u64) {
        sight.bright = dim.clamp(1, 100) as u8;
        sight.support.push("set_bright".into());
    }
    if result.get("r").is_some() {
        let red = result.get("r").and_then(json_u64).unwrap_or(0) as u8;
        let green = result.get("g").and_then(json_u64).unwrap_or(0) as u8;
        let blue = result.get("b").and_then(json_u64).unwrap_or(0) as u8;
        sight.rgb = pack_rgb(red, green, blue);
        sight.support.push("set_rgb".into());
        sight.support.push("set_hsv".into());
        sight.color_mode = 1;
    }
    if let Some(temp) = result.get("temp").and_then(json_u64) {
        if temp > 0 {
            sight.ct = temp.clamp(1700, 6500) as u32;
            sight.color_mode = 2;
        }
        sight.support.push("set_ct_abx".into());
    }
    sight.live = true;
    Ok(sight)
}

async fn wiz_set(ip: Ipv4Addr, method: &str, params: &Value) -> Result<(), String> {
    let mut pilot = serde_json::Map::new();
    match method {
        "set_power" => {
            pilot.insert("state".into(), json!(on_flag(params) == 1));
        }
        "toggle" => {
            let current = wiz_pilot(ip).await?;
            pilot.insert("state".into(), json!(current.power != "on"));
        }
        "set_bright" => {
            pilot.insert("state".into(), json!(true));
            pilot.insert(
                "dimming".into(),
                json!(param_u64(params, 0).unwrap_or(100).clamp(10, 100)),
            );
        }
        "set_rgb" | "set_hsv" => {
            let rgb = if method == "set_rgb" {
                param_u64(params, 0).unwrap_or(0) as u32
            } else {
                let hue = (param_u64(params, 0).unwrap_or(0) % 360) as u16;
                let sat = param_u64(params, 1).unwrap_or(100).clamp(0, 100) as u8;
                let (red, green, blue) = hsv_to_rgb(hue, sat, 100);
                pack_rgb(red, green, blue)
            };
            pilot.insert("state".into(), json!(true));
            pilot.insert("r".into(), json!((rgb >> 16) & 255));
            pilot.insert("g".into(), json!((rgb >> 8) & 255));
            pilot.insert("b".into(), json!(rgb & 255));
        }
        "set_ct_abx" => {
            pilot.insert("state".into(), json!(true));
            pilot.insert(
                "temp".into(),
                json!(param_u64(params, 0).unwrap_or(4000).clamp(2200, 6500)),
            );
        }
        _ => return Err("The WiZ light cannot do that.".into()),
    }
    let value = wiz_rpc(
        ip,
        json!({"method":"setPilot","params": Value::Object(pilot)}),
    )
    .await?;
    if value.get("error").is_some() {
        return Err("The WiZ light rejected the change.".into());
    }
    Ok(())
}

async fn wiz_rpc(ip: Ipv4Addr, payload: Value) -> Result<Value, String> {
    let sock = UdpSocket::bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0)))
        .await
        .map_err(|_| "Could not open a socket.".to_string())?;
    let bytes = payload.to_string();
    sock.send_to(bytes.as_bytes(), SocketAddr::from((ip, 38899)))
        .await
        .map_err(|_| "Could not reach the WiZ light.".to_string())?;
    let mut buf = [0u8; 4096];
    let (size, _) = timeout(IO, sock.recv_from(&mut buf))
        .await
        .map_err(|_| "The WiZ light did not answer.".to_string())?
        .map_err(|_| "read failed".to_string())?;
    serde_json::from_slice(&buf[..size]).map_err(|_| "The WiZ reply was unreadable.".to_string())
}

pub fn govee_scan_packet() -> Vec<u8> {
    br#"{"msg":{"cmd":"scan","data":{"account_topic":"reserve"}}}"#.to_vec()
}

pub fn govee_scan_sight(source: Ipv4Addr, packet: &[u8]) -> Option<(Ipv4Addr, String, String)> {
    let value: Value = serde_json::from_slice(packet).ok()?;
    if value.pointer("/msg/cmd").and_then(|item| item.as_str()) != Some("scan") {
        return None;
    }
    let data = value.pointer("/msg/data")?;
    let ip = data
        .get("ip")
        .and_then(|item| item.as_str())
        .and_then(|text| text.parse().ok())
        .unwrap_or(source);
    let device = data.get("device").and_then(|item| item.as_str()).unwrap_or("");
    let sku = data.get("sku").and_then(|item| item.as_str()).unwrap_or("").to_string();
    if device.is_empty() && sku.is_empty() {
        return None;
    }
    Some((ip, mac_key(device), sku))
}

async fn govee_status(ip: Ipv4Addr, sku: &str) -> Result<Sighting, String> {
    let value = govee_rpc(ip, json!({"msg":{"cmd":"devStatus","data":{}}})).await?;
    let data = value
        .pointer("/msg/data")
        .ok_or_else(|| "not govee".to_string())?;
    if data.get("onOff").is_none() && data.get("brightness").is_none() {
        return Err("not govee".into());
    }
    let mut sight = Sighting::blank(
        &format!("govee:{}", mac_key(&ip.to_string())),
        &ip.to_string(),
        4003,
        "govee",
        "light",
    );
    sight.model = if sku.is_empty() {
        "Govee".into()
    } else {
        sku.to_string()
    };
    sight.power = if data.get("onOff").and_then(json_u64).unwrap_or(0) == 1 {
        "on"
    } else {
        "off"
    }
    .into();
    if let Some(bright) = data.get("brightness").and_then(json_u64) {
        sight.bright = bright.clamp(1, 100) as u8;
    }
    if let Some(color) = data.get("color") {
        let red = color.get("r").and_then(json_u64).unwrap_or(0) as u8;
        let green = color.get("g").and_then(json_u64).unwrap_or(0) as u8;
        let blue = color.get("b").and_then(json_u64).unwrap_or(0) as u8;
        sight.rgb = pack_rgb(red, green, blue);
        sight.color_mode = 1;
    }
    if let Some(temp) = data.get("colorTemInKelvin").and_then(json_u64) {
        if temp > 0 {
            sight.ct = temp.clamp(1700, 9000) as u32;
            sight.color_mode = 2;
        }
    }
    sight.support = vec![
        "set_power".into(),
        "toggle".into(),
        "set_bright".into(),
        "set_rgb".into(),
        "set_hsv".into(),
        "set_ct_abx".into(),
    ];
    sight.live = true;
    Ok(sight)
}

pub async fn govee_with_identity(ip: Ipv4Addr, mac: &str, sku: &str) -> Result<Sighting, String> {
    let mut sight = govee_status(ip, sku).await?;
    if !mac.is_empty() {
        sight.id = format!("govee:{mac}");
    }
    if !sku.is_empty() {
        sight.model = sku.to_string();
    }
    Ok(sight)
}

async fn govee_set(ip: Ipv4Addr, method: &str, params: &Value) -> Result<(), String> {
    let payload = match method {
        "set_power" => json!({"msg":{"cmd":"turn","data":{"value": on_flag(params)}}}),
        "toggle" => {
            let current = govee_status(ip, "").await?;
            json!({"msg":{"cmd":"turn","data":{"value": if current.power == "on" { 0 } else { 1 }}}})
        }
        "set_bright" => json!({"msg":{"cmd":"brightness","data":{"value": param_u64(params, 0).unwrap_or(100).clamp(1, 100)}}}),
        "set_rgb" | "set_hsv" => {
            let rgb = if method == "set_rgb" {
                param_u64(params, 0).unwrap_or(0) as u32
            } else {
                let hue = (param_u64(params, 0).unwrap_or(0) % 360) as u16;
                let sat = param_u64(params, 1).unwrap_or(100).clamp(0, 100) as u8;
                let (red, green, blue) = hsv_to_rgb(hue, sat, 100);
                pack_rgb(red, green, blue)
            };
            json!({"msg":{"cmd":"colorwc","data":{"color":{"r": (rgb >> 16) & 255, "g": (rgb >> 8) & 255, "b": rgb & 255},"colorTemInKelvin":0}}})
        }
        "set_ct_abx" => json!({"msg":{"cmd":"colorwc","data":{"color":{"r":0,"g":0,"b":0},"colorTemInKelvin": param_u64(params, 0).unwrap_or(4000).clamp(2000, 9000)}}}),
        _ => return Err("The Govee light cannot do that.".into()),
    };
    let value = govee_rpc(ip, payload).await?;
    let cmd = value.pointer("/msg/cmd").and_then(|item| item.as_str()).unwrap_or("");
    if cmd.contains("error") {
        return Err("The Govee light rejected the change.".into());
    }
    Ok(())
}

async fn govee_rpc(ip: Ipv4Addr, payload: Value) -> Result<Value, String> {
    let sock = UdpSocket::bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0)))
        .await
        .map_err(|_| "Could not open a socket.".to_string())?;
    let bytes = payload.to_string();
    sock.send_to(bytes.as_bytes(), SocketAddr::from((ip, 4003)))
        .await
        .map_err(|_| "Could not reach the Govee light.".to_string())?;
    let mut buf = [0u8; 4096];
    let (size, _) = timeout(IO, sock.recv_from(&mut buf))
        .await
        .map_err(|_| "The Govee light did not answer.".to_string())?
        .map_err(|_| "read failed".to_string())?;
    serde_json::from_slice(&buf[..size]).map_err(|_| "The Govee reply was unreadable.".to_string())
}

fn locked_sight(id: &str, ip: &str, port: u16, family: &str, model: &str) -> Sighting {
    let mut sight = Sighting::blank(id, ip, port, family, "plug");
    sight.model = model.to_string();
    sight.support = vec!["locked".into()];
    sight.live = true;
    sight
}

fn on_flag(params: &Value) -> u8 {
    match param_str(params, 0).as_deref() {
        Some("on") | Some("ON") | Some("1") | Some("true") => 1,
        _ => 0,
    }
}

fn effect_ms(params: &Value, method: &str) -> u64 {
    let index = params_len_index(method);
    param_u64(params, index).unwrap_or(0)
}

fn param_str(params: &Value, index: usize) -> Option<String> {
    let value = params.as_array()?.get(index)?;
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

fn param_u64(params: &Value, index: usize) -> Option<u64> {
    let value = params.as_array()?.get(index)?;
    json_u64(value)
}

fn json_u64(value: &Value) -> Option<u64> {
    match value {
        Value::Number(number) => number.as_u64().or_else(|| number.as_f64().map(|item| item as u64)),
        Value::String(text) => text.parse().ok(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kasa_roundtrip() {
        let plain = r#"{"system":{"get_sysinfo":null}}"#;
        assert_eq!(kasa_decrypt(&kasa_encrypt(plain)), plain);
    }

    #[test]
    fn kasa_plug_sysinfo() {
        let packet = kasa_encrypt(
            r#"{"system":{"get_sysinfo":{"alias":"Kettle","model":"HS100(US)","deviceId":"abc","sw_ver":"1.2.6","mic_type":"IOT.SMARTPLUGSWITCH","relay_state":1}}}"#,
        );
        let sight = kasa_from_datagram(Ipv4Addr::new(192, 168, 1, 20), &packet).unwrap();
        assert_eq!(sight.id, "kasa:abc");
        assert_eq!(sight.kind, "plug");
        assert_eq!(sight.power, "on");
        assert_eq!(sight.name, "Kettle");
        assert!(sight.support.contains(&"set_power".to_string()));
    }

    #[test]
    fn mdns_ptr_srv_a() {
        let mut packet = vec![0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 2];
        let ptr_name = encode_name("_shelly._tcp.local");
        packet.extend(ptr_name);
        packet.extend_from_slice(&12u16.to_be_bytes());
        packet.extend_from_slice(&1u16.to_be_bytes());
        packet.extend_from_slice(&120u32.to_be_bytes());
        let instance = encode_name("Kitchen._shelly._tcp.local");
        packet.extend_from_slice(&(instance.len() as u16).to_be_bytes());
        packet.extend(instance);
        let srv_name = encode_name("Kitchen._shelly._tcp.local");
        packet.extend(srv_name);
        packet.extend_from_slice(&33u16.to_be_bytes());
        packet.extend_from_slice(&1u16.to_be_bytes());
        packet.extend_from_slice(&120u32.to_be_bytes());
        let host = encode_name("kitchen.local");
        let mut srv = vec![0, 0, 0, 0, 0, 80];
        srv.extend(host);
        packet.extend_from_slice(&(srv.len() as u16).to_be_bytes());
        packet.extend(srv);
        let host_name = encode_name("kitchen.local");
        packet.extend(host_name);
        packet.extend_from_slice(&1u16.to_be_bytes());
        packet.extend_from_slice(&1u16.to_be_bytes());
        packet.extend_from_slice(&120u32.to_be_bytes());
        packet.extend_from_slice(&4u16.to_be_bytes());
        packet.extend_from_slice(&[192, 168, 1, 40]);
        let hits = mdns_services(&packet);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].port, 80);
        assert_eq!(hits[0].ip, Some(Ipv4Addr::new(192, 168, 1, 40)));
        assert!(hits[0].service.contains("shelly"));
    }

    fn encode_name(name: &str) -> Vec<u8> {
        let mut out = Vec::new();
        for label in name.split('.') {
            out.push(label.len() as u8);
            out.extend(label.as_bytes());
        }
        out.push(0);
        out
    }
}
