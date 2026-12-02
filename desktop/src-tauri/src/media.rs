//! Sony BRAVIA (HTTP + IRCC) and IPP printers.
//! Android TV remotes live in `atv`.

use crate::drivers::Sighting;
use serde_json::Value;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;

const IO: Duration = Duration::from_millis(1200);
const CLIENT_ID: &str = "Hearth:desktop";

const WAKE: &str = "AAAAAQAAAAEAAAAuAw==";
const POWER_OFF: &str = "AAAAAQAAAAEAAAAvAw==";
const VOL_UP: &str = "AAAAAQAAAAEAAAASAw==";
const VOL_DOWN: &str = "AAAAAQAAAAEAAAATAw==";
const MUTE: &str = "AAAAAQAAAAEAAAAUAw==";

pub fn bravia_support(paired: bool) -> Vec<String> {
    if paired {
        ["set_power", "set_bright", "key", "volume_up", "volume_down", "mute"]
            .into_iter()
            .map(str::to_string)
            .collect()
    } else {
        vec!["pair".into()]
    }
}

pub fn android_support(paired: bool) -> Vec<String> {
    if paired {
        ["set_power", "key", "volume_up", "volume_down", "mute"]
            .into_iter()
            .map(str::to_string)
            .collect()
    } else {
        vec!["pair".into()]
    }
}

pub async fn describe_screen(ip: Ipv4Addr) -> Result<(String, String, String), String> {
    let body = http(ip, 8008, "GET", "/ssdp/device-desc.xml", None, "", "").await?.1;
    let name = xml_text(&body, "friendlyName");
    let model = xml_text(&body, "modelName");
    let manufacturer = xml_text(&body, "manufacturer");
    if name.is_empty() && model.is_empty() {
        return Err("This host did not describe a screen.".into());
    }
    Ok((name, model, manufacturer))
}

pub fn is_bravia(model: &str, manufacturer: &str) -> bool {
    let model = model.to_ascii_lowercase();
    let manufacturer = manufacturer.to_ascii_lowercase();
    manufacturer.contains("sony") || model.contains("bravia")
}

pub async fn port_open(ip: Ipv4Addr, port: u16) -> bool {
    timeout(Duration::from_millis(400), TcpStream::connect((ip, port)))
        .await
        .ok()
        .and_then(|result| result.ok())
        .is_some()
}

pub async fn bravia_state(ip: Ipv4Addr, id: &str, cookie: Option<&str>, bright: u8) -> Result<Sighting, String> {
    let (power, volume) = bravia_read(ip, cookie).await?;
    let mut sight = screen_sight(id, ip, 80, "bravia", &bravia_support(cookie.is_some()));
    sight.power = power;
    sight.bright = volume.unwrap_or(bright);
    sight.live = true;
    Ok(sight)
}

pub async fn bravia_command(
    ip: Ipv4Addr,
    id: &str,
    cookie: &str,
    method: &str,
    params: &Value,
    bright: u8,
) -> Result<Sighting, String> {
    let bright = if method == "set_bright" {
        param_u64(params, 0).unwrap_or(bright as u64).clamp(0, 100) as u8
    } else {
        bright
    };
    match method {
        "set_power" => {
            let on = param_str(params, 0).unwrap_or_default() != "off";
            ircc(ip, cookie, if on { WAKE } else { POWER_OFF }).await?;
        }
        "set_bright" => {
            let level = param_u64(params, 0).unwrap_or(20).clamp(0, 100);
            audio(
                ip,
                cookie,
                &format!(
                    "{{\"method\":\"setAudioVolume\",\"params\":[{{\"target\":\"speaker\",\"volume\":\"{level}\"}}],\"id\":1,\"version\":\"1.0\"}}"
                ),
            )
            .await?;
        }
        "volume_up" => ircc(ip, cookie, VOL_UP).await?,
        "volume_down" => ircc(ip, cookie, VOL_DOWN).await?,
        "mute" => ircc(ip, cookie, MUTE).await?,
        "key" => {
            let name = param_str(params, 0).unwrap_or_default();
            let code = bravia_code(&name).ok_or_else(|| "That button is not on this remote.".to_string())?;
            ircc(ip, cookie, code).await?;
        }
        _ => return Err("That command is not supported.".into()),
    }
    bravia_state(ip, id, Some(cookie), bright).await
}

pub enum BraviaPair {
    NeedPin,
    Cookie(String),
}

pub async fn bravia_register(ip: Ipv4Addr, pin: Option<&str>) -> Result<BraviaPair, String> {
    let body = format!(
        "{{\"method\":\"actRegister\",\"id\":1,\"version\":\"1.0\",\"params\":[{{\"clientid\":\"{CLIENT_ID}\",\"nickname\":\"Hearth\",\"level\":\"private\"}},[{{\"function\":\"WOL\",\"value\":\"yes\"}}]]}}"
    );
    let auth = match pin.map(str::trim).filter(|pin| !pin.is_empty()) {
        Some(pin) => {
            use base64::{engine::general_purpose::STANDARD, Engine as _};
            format!("Authorization: Basic {}\r\n", STANDARD.encode(format!("{CLIENT_ID}:{pin}")))
        }
        None => String::new(),
    };
    let (status, headers, response) = http_raw(
        ip,
        80,
        "POST",
        "/sony/accessControl",
        Some(body.as_bytes()),
        "application/json",
        &auth,
    )
    .await?;
    let response = String::from_utf8_lossy(&response);
    if let Some(cookie) = cookie_from(&headers) {
        return Ok(BraviaPair::Cookie(cookie));
    }
    if status == 401 || status == 200 {
        return Ok(BraviaPair::NeedPin);
    }
    if response.to_ascii_lowercase().contains("display is turned off") || status == 403 {
        return Err("Turn the TV on with its own remote so it can show a PIN.".into());
    }
    Err(format!("The TV did not start pairing (HTTP {status})."))
}

pub async fn printer_state(ip: Ipv4Addr, id: &str) -> Result<Sighting, String> {
    let body = ipp_get(ip).await?;
    let mut sight = screen_sight(id, ip, 631, "printer", &["status".to_string()]);
    sight.kind = "printer".into();
    sight.fw_ver = printer_summary(&body);
    sight.power = if sight.fw_ver.starts_with("Stopped") {
        "off".into()
    } else {
        "on".into()
    };
    sight.live = true;
    Ok(sight)
}

fn screen_sight(id: &str, ip: Ipv4Addr, port: u16, family: &str, support: &[String]) -> Sighting {
    Sighting {
        id: id.to_string(),
        ip: ip.to_string(),
        port,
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

async fn bravia_read(ip: Ipv4Addr, cookie: Option<&str>) -> Result<(String, Option<u8>), String> {
    let extra = cookie
        .map(|cookie| format!("Cookie: {cookie}\r\n"))
        .unwrap_or_default();
    let power_body = http(
        ip,
        80,
        "POST",
        "/sony/system",
        Some(br#"{"method":"getPowerStatus","params":[],"id":1,"version":"1.0"}"#),
        "application/json",
        &extra,
    )
    .await?
    .1;
    let power = serde_json::from_str::<Value>(&power_body)
        .ok()
        .and_then(|value| {
            value
                .pointer("/result/0/status")
                .and_then(|item| item.as_str())
                .map(str::to_string)
        })
        .unwrap_or_default();
    if power.is_empty() {
        return Err("The TV did not report its power state.".into());
    }
    let power = if power.eq_ignore_ascii_case("active") {
        "on".into()
    } else {
        "off".into()
    };
    let volume = if cookie.is_some() {
        let volume_body = http(
            ip,
            80,
            "POST",
            "/sony/audio",
            Some(br#"{"method":"getVolumeInformation","params":[],"id":1,"version":"1.0"}"#),
            "application/json",
            &extra,
        )
        .await
        .map(|(_, body)| body)
        .unwrap_or_default();
        serde_json::from_str::<Value>(&volume_body)
            .ok()
            .and_then(|value| speaker_volume(&value))
    } else {
        None
    };
    Ok((power, volume))
}

fn speaker_volume(value: &Value) -> Option<u8> {
    let list = value.pointer("/result/0")?.as_array()?;
    let speaker = list.iter().find(|item| item.get("target").and_then(|t| t.as_str()) == Some("speaker"))?;
    let volume = speaker.get("volume")?.as_u64().or_else(|| {
        speaker
            .get("volume")
            .and_then(|item| item.as_str())
            .and_then(|text| text.parse().ok())
    })?;
    Some(volume.min(100) as u8)
}

async fn ircc(ip: Ipv4Addr, cookie: &str, code: &str) -> Result<(), String> {
    let body = format!(
        "<?xml version=\"1.0\"?><s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body><u:X_SendIRCC xmlns:u=\"urn:schemas-sony-com:service:IRCC:1\"><IRCCCode>{code}</IRCCCode></u:X_SendIRCC></s:Body></s:Envelope>"
    );
    let extra = format!(
        "Cookie: {cookie}\r\nSOAPACTION: \"urn:schemas-sony-com:service:IRCC:1#X_SendIRCC\"\r\n"
    );
    let (status, _, _) = http_raw(
        ip,
        80,
        "POST",
        "/sony/IRCC",
        Some(body.as_bytes()),
        "text/xml; charset=UTF-8",
        &extra,
    )
    .await?;
    if status == 403 || status == 401 {
        return Err("Pair this TV again. It refused the saved access.".into());
    }
    if !(200..300).contains(&status) {
        return Err(format!("The TV did not accept that button (HTTP {status})."));
    }
    Ok(())
}

async fn audio(ip: Ipv4Addr, cookie: &str, body: &str) -> Result<(), String> {
    let extra = format!("Cookie: {cookie}\r\n");
    let (status, _, response) = http_raw(
        ip,
        80,
        "POST",
        "/sony/audio",
        Some(body.as_bytes()),
        "application/json",
        &extra,
    )
    .await?;
    let response = String::from_utf8_lossy(&response);
    if status == 403 || status == 401 {
        return Err("Pair this TV again. It refused the saved access.".into());
    }
    if response.contains("\"error\"") {
        return Err("The TV did not change the volume.".into());
    }
    if !(200..300).contains(&status) {
        return Err(format!("The TV did not change the volume (HTTP {status})."));
    }
    Ok(())
}

fn bravia_code(name: &str) -> Option<&'static str> {
    Some(match name {
        "up" => "AAAAAQAAAAEAAAB0Aw==",
        "down" => "AAAAAQAAAAEAAAB1Aw==",
        "left" => "AAAAAQAAAAEAAAA0Aw==",
        "right" => "AAAAAQAAAAEAAAAzAw==",
        "ok" | "enter" => "AAAAAQAAAAEAAABlAw==",
        "home" => "AAAAAQAAAAEAAABgAw==",
        "back" => "AAAAAgAAAJcAAAAjAw==",
        "play" => "AAAAAgAAAJcAAAAaAw==",
        "pause" => "AAAAAgAAAJcAAAAZAw==",
        "mute" => MUTE,
        "volume_up" => VOL_UP,
        "volume_down" => VOL_DOWN,
        _ => return None,
    })
}

fn cookie_from(headers: &str) -> Option<String> {
    for line in headers.lines() {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        if !name.eq_ignore_ascii_case("set-cookie") {
            continue;
        }
        let part = value.split(';').next().unwrap_or(value).trim();
        let Some((name, value)) = part.split_once('=') else {
            continue;
        };
        if name.eq_ignore_ascii_case("auth") && !value.is_empty() {
            return Some(format!("auth={value}"));
        }
    }
    None
}

async fn ipp_get(ip: Ipv4Addr) -> Result<Vec<u8>, String> {
    let mut attrs = Vec::new();
    attrs.push(0x01);
    ipp_attr(&mut attrs, 0x47, "attributes-charset", b"utf-8");
    ipp_attr(&mut attrs, 0x48, "attributes-natural-language", b"en");
    ipp_attr(&mut attrs, 0x45, "printer-uri", format!("ipp://{ip}/ipp/print").as_bytes());
    ipp_attr(&mut attrs, 0x44, "requested-attributes", b"printer-state");
    for name in ["printer-state-reasons", "marker-names", "marker-levels"] {
        ipp_attr(&mut attrs, 0x44, "", name.as_bytes());
    }
    attrs.push(0x03);
    let mut message = vec![0x02, 0x00, 0x00, 0x0b, 0x00, 0x00, 0x00, 0x01];
    message.extend(attrs);
    let (status, _, body) = http_raw(ip, 631, "POST", "/ipp/print", Some(&message), "application/ipp", "").await?;
    if !(200..300).contains(&status) {
        return Err(format!("The printer did not answer (HTTP {status})."));
    }
    Ok(body)
}

fn ipp_attr(out: &mut Vec<u8>, tag: u8, name: &str, value: &[u8]) {
    out.push(tag);
    out.extend((name.len() as u16).to_be_bytes());
    out.extend(name.as_bytes());
    out.extend((value.len() as u16).to_be_bytes());
    out.extend(value);
}

fn printer_summary(body: &[u8]) -> String {
    let attrs = ipp_attributes(body);
    let state = attrs
        .iter()
        .find(|(name, _)| name == "printer-state")
        .and_then(|(_, value)| value.first().cloned())
        .map(|value| match u32::from_be_bytes(value.try_into().unwrap_or([0, 0, 0, 0])) {
            4 => "Printing",
            5 => "Stopped",
            _ => "Idle",
        })
        .unwrap_or("Printer");
    let reasons = attrs
        .iter()
        .find(|(name, _)| name == "printer-state-reasons")
        .map(|(_, values)| {
            values
                .iter()
                .filter_map(|value| std::str::from_utf8(value).ok())
                .filter(|reason| *reason != "none" && !reason.is_empty())
                .map(|reason| reason.replace('-', " "))
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default();
    let names = attrs
        .iter()
        .find(|(name, _)| name == "marker-names")
        .map(|(_, values)| values.clone())
        .unwrap_or_default();
    let levels = attrs
        .iter()
        .find(|(name, _)| name == "marker-levels")
        .map(|(_, values)| values.clone())
        .unwrap_or_default();
    let mut toner = Vec::new();
    for (index, name) in names.iter().enumerate() {
        let Some(level) = levels.get(index) else {
            continue;
        };
        if level.len() != 4 {
            continue;
        }
        let level = i32::from_be_bytes(level.as_slice().try_into().unwrap_or([0, 0, 0, 0]));
        if !(0..=100).contains(&level) {
            continue;
        }
        let label = String::from_utf8_lossy(name);
        toner.push(format!("{label} {level}%"));
    }
    let mut parts = vec![state.to_string()];
    if !reasons.is_empty() {
        parts.push(reasons);
    }
    if !toner.is_empty() {
        parts.push(toner.join(" · "));
    }
    parts.join(" · ")
}

fn ipp_attributes(body: &[u8]) -> Vec<(String, Vec<Vec<u8>>)> {
    if body.len() < 9 {
        return Vec::new();
    }
    let mut data = &body[8..];
    let mut out: Vec<(String, Vec<Vec<u8>>)> = Vec::new();
    while data.len() >= 1 {
        let tag = data[0];
        data = &data[1..];
        if tag == 0x03 {
            break;
        }
        if tag < 0x10 {
            continue;
        }
        if data.len() < 2 {
            break;
        }
        let name_len = u16::from_be_bytes([data[0], data[1]]) as usize;
        data = &data[2..];
        if data.len() < name_len + 2 {
            break;
        }
        let name = String::from_utf8_lossy(&data[..name_len]).to_string();
        data = &data[name_len..];
        let value_len = u16::from_be_bytes([data[0], data[1]]) as usize;
        data = &data[2..];
        if data.len() < value_len {
            break;
        }
        let value = data[..value_len].to_vec();
        data = &data[value_len..];
        if name.is_empty() {
            if let Some(last) = out.last_mut() {
                last.1.push(value);
            }
        } else {
            out.push((name, vec![value]));
        }
    }
    out
}

fn xml_text(xml: &str, tag: &str) -> String {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    xml.split_once(&open)
        .and_then(|(_, rest)| rest.split_once(&close))
        .map(|(value, _)| value.trim().to_string())
        .unwrap_or_default()
}

fn param_str(params: &Value, index: usize) -> Option<String> {
    params.as_array()?.get(index)?.as_str().map(str::to_string)
}

fn param_u64(params: &Value, index: usize) -> Option<u64> {
    let value = params.as_array()?.get(index)?;
    value
        .as_u64()
        .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
}

async fn http(
    ip: Ipv4Addr,
    port: u16,
    method: &str,
    path: &str,
    body: Option<&[u8]>,
    content_type: &str,
    extra: &str,
) -> Result<(u16, String), String> {
    let (status, _, response) = http_raw(ip, port, method, path, body, content_type, extra).await?;
    if !(200..300).contains(&status) {
        return Err(format!("HTTP {status}"));
    }
    Ok((status, String::from_utf8_lossy(&response).into_owned()))
}

async fn http_raw(
    ip: Ipv4Addr,
    port: u16,
    method: &str,
    path: &str,
    body: Option<&[u8]>,
    content_type: &str,
    extra: &str,
) -> Result<(u16, String, Vec<u8>), String> {
    let addr = SocketAddr::new(IpAddr::V4(ip), port);
    let mut stream = timeout(IO, TcpStream::connect(addr))
        .await
        .map_err(|_| "timed out".to_string())?
        .map_err(|_| "connection refused".to_string())?;
    let host = if port == 80 { ip.to_string() } else { format!("{ip}:{port}") };
    let mut head = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n{extra}");
    if let Some(body) = body {
        if !content_type.is_empty() {
            head.push_str(&format!("Content-Type: {content_type}\r\n"));
        }
        head.push_str(&format!("Content-Length: {}\r\n", body.len()));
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
    timeout(Duration::from_secs(2), stream.read_to_end(&mut buf))
        .await
        .map_err(|_| "timed out".to_string())?
        .map_err(|_| "read failed".to_string())?;
    let split = buf.windows(4).position(|window| window == b"\r\n\r\n");
    let (head, response) = match split {
        Some(index) => (&buf[..index], buf[index + 4..].to_vec()),
        None => (buf.as_slice(), Vec::new()),
    };
    let head = String::from_utf8_lossy(head).into_owned();
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse().ok())
        .unwrap_or(0);
    Ok((status, head, response))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn printer_summary_reads_state_and_markers() {
        let mut body = vec![0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x01];
        ipp_attr(&mut body, 0x23, "printer-state", &4u32.to_be_bytes());
        ipp_attr(&mut body, 0x44, "printer-state-reasons", b"toner-low-warning");
        ipp_attr(&mut body, 0x42, "marker-names", b"BK");
        ipp_attr(&mut body, 0x42, "", b"C");
        ipp_attr(&mut body, 0x21, "marker-levels", &20u32.to_be_bytes());
        ipp_attr(&mut body, 0x21, "", &80u32.to_be_bytes());
        body.push(0x03);
        assert_eq!(
            printer_summary(&body),
            "Printing · toner low warning · BK 20% · C 80%"
        );
    }

    #[test]
    fn sony_is_a_bravia() {
        assert!(is_bravia("BRAVIA 2015", "Sony"));
        assert!(!is_bravia("SHIELD Android TV", "NVIDIA"));
    }
}
