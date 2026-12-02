use base64::{engine::general_purpose::STANDARD, Engine as _};

/// Yeelight advertisement fields we care about. Missing optional fields keep
/// whatever the device last reported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Advertisement {
    pub id: String,
    pub ip: String,
    pub port: u16,
    pub model: String,
    pub fw_ver: String,
    pub support: Vec<String>,
    pub power: Option<String>,
    pub bright: Option<u8>,
    pub color_mode: Option<u8>,
    pub ct: Option<u32>,
    pub rgb: Option<u32>,
    pub hue: Option<u16>,
    pub sat: Option<u8>,
    pub name: Option<String>,
}

/// Parse a Yeelight SSDP response or NOTIFY advertisement.
///
/// These are HTTP-like header blocks, not standard SSDP on port 1900.
/// `Location: yeelight://ip:port` carries the control endpoint.
pub fn parse_advertisement(text: &str) -> Option<Advertisement> {
    if text.starts_with("M-SEARCH") {
        return None;
    }

    let mut headers: Vec<(String, String)> = Vec::new();
    for line in text.split(['\r', '\n']) {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some((key, value)) = line.split_once(':') {
            headers.push((key.trim().to_ascii_lowercase(), value.trim().to_string()));
        }
    }

    let location = headers.iter().find(|(k, _)| k == "location")?.1.as_str();
    let (ip, port) = parse_location(location)?;
    let id = headers
        .iter()
        .find(|(k, _)| k == "id")
        .map(|(_, v)| v.clone())
        .filter(|v| !v.is_empty())?;

    let value = |name: &str| -> Option<String> {
        headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone())
    };

    let support = value("support")
        .map(|raw| {
            raw.split_whitespace()
                .filter(|part| !part.is_empty())
                .map(|part| part.to_string())
                .collect()
        })
        .unwrap_or_default();

    Some(Advertisement {
        id,
        ip,
        port,
        model: value("model").unwrap_or_default(),
        fw_ver: value("fw_ver").unwrap_or_default(),
        support,
        power: value("power").map(|p| p.to_ascii_lowercase()),
        bright: value("bright").and_then(|v| parse_clamped_u8(&v, 0, 100)),
        color_mode: value("color_mode").and_then(|v| parse_clamped_u8(&v, 0, 3)),
        ct: value("ct").and_then(|v| v.parse().ok()),
        rgb: value("rgb").and_then(|v| v.parse().ok()),
        hue: value("hue").and_then(|v| v.parse().ok()),
        sat: value("sat").and_then(|v| parse_clamped_u8(&v, 0, 100)),
        name: value("name").map(|raw| decode_name(&raw)),
    })
}

pub fn parse_location(value: &str) -> Option<(String, u16)> {
    let rest = value.trim().strip_prefix("yeelight://")?;
    if let Some(rest) = rest.strip_prefix('[') {
        let (ip, port) = rest.split_once("]:")?;
        let port = port.parse().ok()?;
        return Some((ip.to_string(), port));
    }
    let (ip, port) = rest.rsplit_once(':')?;
    if ip.is_empty() {
        return None;
    }
    Some((ip.to_string(), port.parse().ok()?))
}

/// Advertised names are base64. Plain text is kept when it does not round-trip.
pub fn decode_name(raw: &str) -> String {
    let raw = raw.trim();
    if raw.is_empty() {
        return String::new();
    }
    if let Some(text) = try_base64(raw) {
        let encoded = STANDARD.encode(text.as_bytes());
        if encoded == raw {
            return text;
        }
    }
    raw.to_string()
}

fn try_base64(raw: &str) -> Option<String> {
    let bytes = STANDARD.decode(raw).ok()?;
    let text = String::from_utf8(bytes).ok()?;
    if text.is_empty() || text.chars().any(|c| c.is_control() && c != '\t') {
        return None;
    }
    Some(text)
}

fn parse_clamped_u8(value: &str, min: u8, max: u8) -> Option<u8> {
    let parsed: u32 = value.parse().ok()?;
    Some(parsed.clamp(min as u32, max as u32) as u8)
}

pub fn hsv_to_rgb(hue: u16, sat: u8, value: u8) -> (u8, u8, u8) {
    let h = (hue % 360) as f32;
    let s = (sat as f32 / 100.0).clamp(0.0, 1.0);
    let v = (value as f32 / 100.0).clamp(0.0, 1.0);
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = v - c;
    let (r, g, b) = match h as u16 {
        0..=59 => (c, x, 0.0),
        60..=119 => (x, c, 0.0),
        120..=179 => (0.0, c, x),
        180..=239 => (0.0, x, c),
        240..=299 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let channel = |n: f32| ((n + m) * 255.0).round() as u8;
    (channel(r), channel(g), channel(b))
}

pub fn pack_rgb(r: u8, g: u8, b: u8) -> u32 {
    ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
HTTP/1.1 200 OK\r\n\
Cache-Control: max-age=3600\r\n\
Location: yeelight://192.168.1.239:55443\r\n\
id: 0x000000000015243f\r\n\
model: color\r\n\
fw_ver: 18\r\n\
support: get_prop set_power toggle set_bright set_ct_abx set_rgb set_hsv set_name\r\n\
power: on\r\n\
bright: 80\r\n\
color_mode: 1\r\n\
ct: 4000\r\n\
rgb: 16711680\r\n\
hue: 0\r\n\
sat: 100\r\n\
name: TGFtcA==\r\n";

    #[test]
    fn parses_search_response() {
        let ad = parse_advertisement(SAMPLE).expect("advertisement");
        assert_eq!(ad.id, "0x000000000015243f");
        assert_eq!(ad.ip, "192.168.1.239");
        assert_eq!(ad.port, 55443);
        assert_eq!(ad.model, "color");
        assert_eq!(ad.fw_ver, "18");
        assert!(ad.support.contains(&"set_rgb".to_string()));
        assert_eq!(ad.power.as_deref(), Some("on"));
        assert_eq!(ad.bright, Some(80));
        assert_eq!(ad.rgb, Some(16_711_680));
        assert_eq!(ad.name.as_deref(), Some("Lamp"));
    }

    #[test]
    fn ignores_our_own_search() {
        let text = "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1982\r\nST: wifi_bulb\r\n";
        assert!(parse_advertisement(text).is_none());
    }

    #[test]
    fn keeps_plain_names() {
        assert_eq!(decode_name("Kitchen"), "Kitchen");
        assert_eq!(decode_name(""), "");
    }

    #[test]
    fn red_hsv() {
        assert_eq!(hsv_to_rgb(0, 100, 100), (255, 0, 0));
        assert_eq!(pack_rgb(255, 0, 0), 0xFF0000);
    }
}
