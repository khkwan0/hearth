//! MCP server for the running Hearth app.
//!
//! The window writes a snapshot of every device. `hearth-desktop --mcp` speaks
//! MCP on stdin/stdout and answers from that snapshot, so an assistant can see
//! addresses, open ports, and whether this interface can control each device.

use crate::hub::Device;
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::path::PathBuf;

const METHODS: &[&str] = &[
    "set_power",
    "toggle",
    "set_bright",
    "set_rgb",
    "set_hsv",
    "set_ct_abx",
    "set_name",
    "key",
    "volume_up",
    "volume_down",
    "mute",
];

pub fn snapshot_path() -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
        .or_else(|| {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share"))
        })
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    base.join("hearth").join("devices.json")
}

pub fn publish(devices: &[Device]) {
    let path = snapshot_path();
    let Some(dir) = path.parent() else {
        return;
    };
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let body = match serde_json::to_vec(&inventory(devices)) {
        Ok(body) => body,
        Err(_) => return,
    };
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, body).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

pub fn serve_stdio() {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else {
            break;
        };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(message) = serde_json::from_str::<Value>(line) else {
            let _ = write_message(&mut stdout, &error(Value::Null, -32700, "Parse error"));
            continue;
        };
        if message.get("id").is_none() {
            continue;
        }
        let id = message.get("id").cloned().unwrap_or(Value::Null);
        let method = message.get("method").and_then(|item| item.as_str()).unwrap_or("");
        let response = match method {
            "initialize" => ok(
                id,
                json!({
                    "protocolVersion": "2024-11-05",
                    "capabilities": { "tools": { "listChanged": false } },
                    "serverInfo": { "name": "hearth", "version": "0.1.0" }
                }),
            ),
            "ping" => ok(id, json!({})),
            "tools/list" => ok(id, json!({ "tools": tools() })),
            "tools/call" => ok(id, call_tool(message.get("params").unwrap_or(&Value::Null))),
            _ => error(id, -32601, "Method not found"),
        };
        if write_message(&mut stdout, &response).is_err() {
            break;
        }
    }
}

fn tools() -> Vec<Value> {
    vec![
        json!({
            "name": "list_devices",
            "description": "List every device Hearth has seen on the local network, including address, open ports, capabilities, and whether this app can control it.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        }),
        json!({
            "name": "get_device",
            "description": "Return one device by id or IP address, with open ports and whether Hearth can control it.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Hearth device id" },
                    "ip": { "type": "string", "description": "IPv4 address" }
                },
                "additionalProperties": false
            }
        }),
    ]
}

fn call_tool(params: &Value) -> Value {
    let name = params.get("name").and_then(|item| item.as_str()).unwrap_or("");
    let arguments = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
    let result = match name {
        "list_devices" => match load_inventory() {
            Ok(inventory) => text(&inventory.to_string()),
            Err(message) => tool_error(&message),
        },
        "get_device" => match load_inventory() {
            Ok(inventory) => get_device(&inventory, &arguments),
            Err(message) => tool_error(&message),
        },
        _ => tool_error("Unknown tool"),
    };
    result
}

fn get_device(inventory: &Value, arguments: &Value) -> Value {
    let id = arguments.get("id").and_then(|item| item.as_str()).unwrap_or("");
    let ip = arguments.get("ip").and_then(|item| item.as_str()).unwrap_or("");
    if id.is_empty() && ip.is_empty() {
        return tool_error("Pass an id or an ip.");
    }
    let devices = inventory.get("devices").and_then(|item| item.as_array());
    let Some(devices) = devices else {
        return tool_error("The device list is missing.");
    };
    let found = devices.iter().find(|device| {
        device.get("id").and_then(|item| item.as_str()) == Some(id) && !id.is_empty()
            || device.get("ip").and_then(|item| item.as_str()) == Some(ip) && !ip.is_empty()
    });
    match found {
        Some(device) => text(&device.to_string()),
        None => tool_error("No device with that id or address."),
    }
}

fn load_inventory() -> Result<Value, String> {
    let path = snapshot_path();
    let bytes = std::fs::read(&path).map_err(|_| {
        "Hearth is not running, so there is no device list yet. Open the Hearth window and try again.".to_string()
    })?;
    serde_json::from_slice(&bytes).map_err(|_| "The device list could not be read.".to_string())
}

fn inventory(devices: &[Device]) -> Value {
    let reported: Vec<Value> = devices.iter().map(report_device).collect();
    let controllable = reported
        .iter()
        .filter(|device| device.get("controllable").and_then(|item| item.as_bool()) == Some(true))
        .count();
    json!({
        "devices": reported,
        "count": reported.len(),
        "controllableCount": controllable
    })
}

fn report_device(device: &Device) -> Value {
    let (controllable, control) = assess(device);
    json!({
        "id": device.id,
        "name": device.name,
        "ip": device.ip,
        "port": device.port,
        "family": device.family,
        "kind": device.kind,
        "model": device.model,
        "firmware": device.fw_ver,
        "link": device.link,
        "power": device.power,
        "bright": device.bright,
        "capabilities": device.support,
        "portsChecked": device.ports_checked,
        "openPorts": device.services.iter().map(|service| parse_service(service)).collect::<Vec<_>>(),
        "controllable": controllable,
        "control": control
    })
}

fn assess(device: &Device) -> (bool, String) {
    if device.family == "printer" {
        return (
            false,
            "Hearth reads this printer over IPP, including its state and toner. It does not submit or cancel jobs.".into(),
        );
    }
    if device.support.iter().any(|item| item == "pair")
        && matches!(device.family.as_str(), "bravia" | "androidtv")
    {
        return (
            false,
            "Hearth speaks this TV's remote protocol. Pair it and enter the code shown on the screen.".into(),
        );
    }
    if device.family == "network" || device.support.iter().any(|item| item == "presence") {
        return (
            false,
            "Hearth can see this host, but it does not speak a light or plug protocol, so the interface cannot control it.".into(),
        );
    }
    if device.support.iter().any(|item| item == "locked") {
        return (false, "This device is password protected, so Hearth cannot control it.".into());
    }
    if device.family == "hue-bridge" || device.support.iter().any(|item| item == "pair") {
        return (
            false,
            "This Hue bridge must be paired from Hearth before its lights can be controlled.".into(),
        );
    }
    let advertised: Vec<&str> = if device.support.is_empty() {
        METHODS.to_vec()
    } else {
        device
            .support
            .iter()
            .map(String::as_str)
            .filter(|item| METHODS.contains(item))
            .collect()
    };
    if advertised.iter().any(|item| *item == "set_power" || *item == "toggle" || *item == "set_bright") {
        let family = if device.family.is_empty() { "yeelight" } else { device.family.as_str() };
        return (
            true,
            format!("Hearth can control this {family} device ({})", advertised.join(", ")),
        );
    }
    (
        false,
        "Hearth sees this device, but it did not advertise a power or brightness control.".into(),
    )
}

fn parse_service(raw: &str) -> Value {
    let mut parts = raw.splitn(2, ' ');
    let head = parts.next().unwrap_or("");
    let service = parts.next().unwrap_or("").to_string();
    let (port, protocol) = if let Some((port, protocol)) = head.split_once('/') {
        (port.parse::<u16>().unwrap_or(0), protocol.to_string())
    } else {
        (head.parse::<u16>().unwrap_or(0), "tcp".into())
    };
    json!({ "port": port, "protocol": protocol, "service": service })
}

fn text(body: &str) -> Value {
    json!({
        "content": [{ "type": "text", "text": body }],
        "isError": false
    })
}

fn tool_error(message: &str) -> Value {
    json!({
        "content": [{ "type": "text", "text": message }],
        "isError": true
    })
}

fn ok(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn error(id: Value, code: i32, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn write_message(stdout: &mut impl Write, message: &Value) -> std::io::Result<()> {
    writeln!(stdout, "{message}")?;
    stdout.flush()
}
