//! Android TV Remote v2, the protocol on port 6466 (SHIELD, and other Cast devices).
//! Pairing on 6467 shows a short hex code on the TV. The same client certificate
//! is then accepted on the command connection.

use rcgen::{CertificateParams, DnType, KeyPair, PKCS_RSA_SHA256};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, Error, SignatureScheme};
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;

const PAIR_PORT: u16 = 6467;
const CMD_PORT: u16 = 6466;

#[derive(Clone)]
pub struct Identity {
    pub cert: Vec<u8>,
    pub key: Vec<u8>,
}

pub enum Command {
    Power(bool),
    Key(String),
}

pub enum State {
    Power(bool),
    Volume { level: u8 },
}

pub fn generate() -> Result<Identity, String> {
    let key = KeyPair::generate_for(&PKCS_RSA_SHA256).map_err(|err| err.to_string())?;
    let mut params = CertificateParams::new(Vec::<String>::new()).map_err(|err| err.to_string())?;
    params
        .distinguished_name
        .push(DnType::CommonName, "Hearth");
    params.is_ca = rcgen::IsCa::NoCa;
    let cert = params.self_signed(&key).map_err(|err| err.to_string())?;
    Ok(Identity {
        cert: cert.der().to_vec(),
        key: key.serialize_der(),
    })
}

pub async fn pair(
    ip: &str,
    identity: &Identity,
    mut pins: mpsc::UnboundedReceiver<String>,
) -> Result<(), String> {
    let ip = parse_ip(ip)?;
    let (mut stream, server) = tls(ip, PAIR_PORT, identity).await?;
    send(&mut stream, &message_request()).await?;
    wait_field(&mut stream, 11).await?;
    send(&mut stream, &message_options()).await?;
    wait_field(&mut stream, 20).await?;
    send(&mut stream, &message_config()).await?;
    wait_field(&mut stream, 31).await?;
    let pin = tokio::time::timeout(Duration::from_secs(90), pins.recv())
        .await
        .map_err(|_| "The code timed out. Show it on the TV again.".to_string())?
        .ok_or_else(|| "Pairing was cancelled.".to_string())?;
    let secret = code_secret(&identity.cert, &server, &pin)?;
    send(&mut stream, &message_secret(&secret)).await?;
    let ack = recv_timeout(&mut stream, Duration::from_secs(8)).await?;
    let status = field_varint(&ack, 2).unwrap_or(0);
    if status == 200 {
        Ok(())
    } else if status == 402 {
        Err("That code was not accepted.".into())
    } else {
        Err(format!("The TV rejected pairing ({status})."))
    }
}

pub async fn run<F>(ip: &str, identity: Identity, mut cmds: mpsc::UnboundedReceiver<Command>, mut on_state: F)
where
    F: FnMut(State),
{
    let Ok(ip) = parse_ip(ip) else {
        return;
    };
    loop {
        if let Err(err) = session(ip, &identity, &mut cmds, &mut on_state).await {
            eprintln!("hearth: android tv {ip}: {err}");
        }
        tokio::time::sleep(Duration::from_secs(4)).await;
    }
}

async fn session<F>(
    ip: std::net::Ipv4Addr,
    identity: &Identity,
    cmds: &mut mpsc::UnboundedReceiver<Command>,
    on_state: &mut F,
) -> Result<(), String>
where
    F: FnMut(State),
{
    let (stream, _) = tls(ip, CMD_PORT, identity).await?;
    let (mut read, mut write) = tokio::io::split(stream);
    send(&mut write, &message_configure()).await?;
    send(&mut write, &message_active()).await?;
    let (frames_tx, mut frames) = mpsc::channel::<Vec<u8>>(8);
    tokio::spawn(async move {
        loop {
            match read_frame(&mut read).await {
                Ok(frame) => {
                    if frames_tx.send(frame).await.is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });
    loop {
        tokio::select! {
            cmd = cmds.recv() => {
                let Some(cmd) = cmd else {
                    return Ok(());
                };
                let name = match cmd {
                    Command::Power(true) => "on",
                    Command::Power(false) => "off",
                    Command::Key(name) => {
                        let owned = name;
                        send_key(&mut write, &owned).await?;
                        continue;
                    }
                };
                send_key(&mut write, name).await?;
            }
            frame = frames.recv() => {
                let Some(frame) = frame else {
                    return Err("The TV closed the remote connection.".into());
                };
                if let Some(ping) = nested_varint(&frame, 8, 1) {
                    send(&mut write, &message_pong(ping)).await?;
                }
                if let Some(started) = nested_varint(&frame, 40, 1) {
                    on_state(State::Power(started != 0));
                }
                if let Some(level) = nested_varint(&frame, 50, 7) {
                    let max = nested_varint(&frame, 50, 6).unwrap_or(100).max(1);
                    let pct = ((level.saturating_mul(100)) / max).min(100) as u8;
                    on_state(State::Volume { level: pct });
                }
            }
        }
    }
}

async fn send_key(write: &mut (impl AsyncWrite + Unpin), name: &str) -> Result<(), String> {
    let Some(code) = key_code(name) else {
        return Err("That button is not on this remote.".into());
    };
    send(write, &message_key(code)).await
}

fn key_code(name: &str) -> Option<u64> {
    Some(match name {
        "on" => 224,
        "off" => 223,
        "home" => 3,
        "back" => 4,
        "up" => 19,
        "down" => 20,
        "left" => 21,
        "right" => 22,
        "ok" | "enter" => 23,
        "volume_up" => 24,
        "volume_down" => 25,
        "power" => 26,
        "play" | "pause" => 85,
        "mute" => 164,
        _ => return None,
    })
}

fn parse_ip(ip: &str) -> Result<std::net::Ipv4Addr, String> {
    ip.parse()
        .map_err(|_| "That TV has no usable address.".to_string())
}

async fn tls(
    ip: std::net::Ipv4Addr,
    port: u16,
    identity: &Identity,
) -> Result<(TlsStream<TcpStream>, Vec<u8>), String> {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let provider = rustls::crypto::aws_lc_rs::default_provider();
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .map_err(|err| err.to_string())?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AcceptCert {
            captured: captured.clone(),
        }))
        .with_client_auth_cert(
            vec![CertificateDer::from(identity.cert.clone())],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(identity.key.clone())),
        )
        .map_err(|_| "The saved TV certificate could not be used.".to_string())?;
    let connector = TlsConnector::from(Arc::new(config));
    let tcp = tokio::time::timeout(Duration::from_secs(3), TcpStream::connect((ip, port)))
        .await
        .map_err(|_| format!("The TV did not answer on port {port}."))?
        .map_err(|_| format!("Port {port} on the TV is closed."))?;
    let name = ServerName::try_from("androidtv.local")
        .map_err(|_| "The TV address could not be used.".to_string())?;
    let stream = connector
        .connect(name, tcp)
        .await
        .map_err(|_| "The TV refused the remote connection.".to_string())?;
    let server = captured.lock().unwrap_or_else(|err| err.into_inner()).clone();
    if server.is_empty() {
        return Err("The TV did not present a certificate.".into());
    }
    Ok((stream, server))
}

#[derive(Debug)]
struct AcceptCert {
    captured: Arc<Mutex<Vec<u8>>>,
}

impl ServerCertVerifier for AcceptCert {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        *self.captured.lock().unwrap_or_else(|err| err.into_inner()) = end_entity.as_ref().to_vec();
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![
            SignatureScheme::RSA_PKCS1_SHA256,
            SignatureScheme::RSA_PKCS1_SHA384,
            SignatureScheme::RSA_PKCS1_SHA512,
            SignatureScheme::RSA_PSS_SHA256,
            SignatureScheme::RSA_PSS_SHA384,
            SignatureScheme::RSA_PSS_SHA512,
            SignatureScheme::ECDSA_NISTP256_SHA256,
            SignatureScheme::ECDSA_NISTP384_SHA384,
            SignatureScheme::ED25519,
        ]
    }
}

fn code_secret(client_der: &[u8], server_der: &[u8], pin: &str) -> Result<Vec<u8>, String> {
    let pin = pin.trim().to_ascii_lowercase();
    if pin.len() < 2 || pin.len() % 2 != 0 || !pin.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return Err("Enter the hex code shown on the TV.".into());
    }
    let pin_bytes = hex_decode(&pin)?;
    let (client_mod, client_exp) = rsa_parts(client_der)?;
    let (server_mod, server_exp) = rsa_parts(server_der)?;
    let mut hasher = Sha256::new();
    hasher.update(client_mod);
    hasher.update(client_exp);
    hasher.update(server_mod);
    hasher.update(server_exp);
    hasher.update(pin_bytes);
    Ok(hasher.finalize().to_vec())
}

fn rsa_parts(der: &[u8]) -> Result<(Vec<u8>, Vec<u8>), String> {
    let key = find_rsa_key(der).ok_or_else(|| "This TV does not use an RSA remote certificate.".to_string())?;
    let mut data = key;
    let (_, body, _) = read_tlv(data).ok_or_else(|| "This TV does not use an RSA remote certificate.".to_string())?;
    data = body;
    let (_, modulus, rest) = read_tlv(data).ok_or_else(|| "This TV does not use an RSA remote certificate.".to_string())?;
    let (_, exponent, _) = read_tlv(rest).ok_or_else(|| "This TV does not use an RSA remote certificate.".to_string())?;
    Ok((unsigned(modulus), unsigned(exponent)))
}

fn unsigned(bytes: &[u8]) -> Vec<u8> {
    let start = bytes.iter().position(|byte| *byte != 0).unwrap_or(0);
    bytes[start.min(bytes.len().saturating_sub(1))..].to_vec()
}

fn find_rsa_key(data: &[u8]) -> Option<&[u8]> {
    let mut rest = data;
    while let Some((tag, content, next)) = read_tlv(rest) {
        if tag == 0x03 && content.first() == Some(&0) && content.get(1) == Some(&0x30) {
            return Some(&content[1..]);
        }
        if tag & 0x20 != 0 {
            if let Some(found) = find_rsa_key(content) {
                return Some(found);
            }
        }
        rest = next;
    }
    None
}

fn read_tlv(data: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    if data.len() < 2 {
        return None;
    }
    let tag = data[0];
    let (len, header) = if data[1] & 0x80 == 0 {
        (data[1] as usize, 2)
    } else {
        let count = (data[1] & 0x7f) as usize;
        if count == 0 || count > 3 || data.len() < 2 + count {
            return None;
        }
        let mut len = 0usize;
        for byte in &data[2..2 + count] {
            len = (len << 8) | *byte as usize;
        }
        (len, 2 + count)
    };
    if data.len() < header + len {
        return None;
    }
    Some((tag, &data[header..header + len], &data[header + len..]))
}

fn hex_decode(text: &str) -> Result<Vec<u8>, String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    let mut i = 0;
    while i + 1 < bytes.len() {
        let hi = hex_nibble(bytes[i])?;
        let lo = hex_nibble(bytes[i + 1])?;
        out.push((hi << 4) | lo);
        i += 2;
    }
    Ok(out)
}

fn hex_nibble(byte: u8) -> Result<u8, String> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        _ => Err("Enter the hex code shown on the TV.".into()),
    }
}

fn message_request() -> Vec<u8> {
    let mut body = field_str(1, "androidtvremote2");
    body.extend(field_str(2, "Hearth"));
    envelope(10, &body)
}

fn message_options() -> Vec<u8> {
    let encoding = {
        let mut body = field_var(1, 3);
        body.extend(field_var(2, 4));
        body
    };
    let mut option = field_msg(1, &encoding);
    option.extend(field_var(3, 1));
    envelope(20, &option)
}

fn message_config() -> Vec<u8> {
    let encoding = {
        let mut body = field_var(1, 3);
        body.extend(field_var(2, 4));
        body
    };
    let mut config = field_msg(1, &encoding);
    config.extend(field_var(2, 1));
    envelope(30, &config)
}

fn message_secret(secret: &[u8]) -> Vec<u8> {
    envelope(40, &field_bytes(1, secret))
}

fn message_configure() -> Vec<u8> {
    let mut info = field_str(1, "Hearth");
    info.extend(field_str(2, "Hearth"));
    info.extend(field_var(3, 1));
    info.extend(field_str(4, "1"));
    info.extend(field_str(5, "local.hearth.desktop"));
    info.extend(field_str(6, "1.0.0"));
    let mut configure = field_var(1, 622);
    configure.extend(field_msg(2, &info));
    field_msg(1, &configure)
}

fn message_active() -> Vec<u8> {
    field_msg(2, &field_var(1, 622))
}

fn message_key(code: u64) -> Vec<u8> {
    let mut body = field_var(1, code);
    body.extend(field_var(2, 3));
    field_msg(10, &body)
}

fn message_pong(val: u64) -> Vec<u8> {
    field_msg(9, &field_var(1, val))
}

fn envelope(field: u32, body: &[u8]) -> Vec<u8> {
    let mut msg = field_var(1, 2);
    msg.extend(field_var(2, 200));
    msg.extend(field_msg(field, body));
    msg
}

async fn wait_field(stream: &mut TlsStream<TcpStream>, field: u32) -> Result<(), String> {
    for _ in 0..6 {
        let frame = recv_timeout(stream, Duration::from_secs(8)).await?;
        if has_field(&frame, field) {
            let status = field_varint(&frame, 2).unwrap_or(200);
            if status != 200 && status != 0 {
                return Err(format!("The TV rejected pairing ({status})."));
            }
            return Ok(());
        }
    }
    Err("The TV stopped in the middle of pairing.".into())
}

async fn recv_timeout(stream: &mut TlsStream<TcpStream>, wait: Duration) -> Result<Vec<u8>, String> {
    tokio::time::timeout(wait, read_frame(stream))
        .await
        .map_err(|_| "The TV stopped answering during pairing.".to_string())?
}

async fn send(stream: &mut (impl AsyncWrite + Unpin), payload: &[u8]) -> Result<(), String> {
    let len = (payload.len() as u32).to_be_bytes();
    stream
        .write_all(&len)
        .await
        .map_err(|_| "The TV connection closed.".to_string())?;
    stream
        .write_all(payload)
        .await
        .map_err(|_| "The TV connection closed.".to_string())?;
    stream
        .flush()
        .await
        .map_err(|_| "The TV connection closed.".to_string())
}

async fn read_frame(stream: &mut (impl AsyncRead + Unpin)) -> Result<Vec<u8>, String> {
    let mut len_buf = [0u8; 4];
    stream
        .read_exact(&mut len_buf)
        .await
        .map_err(|_| "The TV closed the connection.".to_string())?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len > 1024 * 1024 {
        return Err("The TV sent an unexpected message.".into());
    }
    let mut buf = vec![0u8; len];
    stream
        .read_exact(&mut buf)
        .await
        .map_err(|_| "The TV closed the connection.".to_string())?;
    Ok(buf)
}

fn field_var(field: u32, value: u64) -> Vec<u8> {
    let mut out = key(field, 0);
    out.extend(varint(value));
    out
}

fn field_bytes(field: u32, bytes: &[u8]) -> Vec<u8> {
    let mut out = key(field, 2);
    out.extend(varint(bytes.len() as u64));
    out.extend(bytes);
    out
}

fn field_str(field: u32, text: &str) -> Vec<u8> {
    field_bytes(field, text.as_bytes())
}

fn field_msg(field: u32, body: &[u8]) -> Vec<u8> {
    field_bytes(field, body)
}

fn key(field: u32, wire: u32) -> Vec<u8> {
    varint(((field as u64) << 3) | wire as u64)
}

fn varint(mut value: u64) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let mut byte = (value & 0x7f) as u8;
        value >>= 7;
        if value != 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if value == 0 {
            break;
        }
    }
    out
}

fn has_field(data: &[u8], field: u32) -> bool {
    fields(data).iter().any(|item| item.0 == field)
}

fn field_varint(data: &[u8], field: u32) -> Option<u64> {
    fields(data).into_iter().find_map(|(num, value)| match value {
        Field::Varint(value) if num == field => Some(value),
        _ => None,
    })
}

fn nested_varint(data: &[u8], field: u32, inner: u32) -> Option<u64> {
    let bytes = fields(data).into_iter().find_map(|(num, value)| match value {
        Field::Bytes(bytes) if num == field => Some(bytes),
        _ => None,
    })?;
    field_varint(&bytes, inner)
}

enum Field {
    Varint(u64),
    Bytes(Vec<u8>),
}

fn fields(mut data: &[u8]) -> Vec<(u32, Field)> {
    let mut out = Vec::new();
    while !data.is_empty() {
        let Some((key, rest)) = take_varint(data) else {
            break;
        };
        data = rest;
        let field = (key >> 3) as u32;
        let wire = key & 7;
        match wire {
            0 => {
                let Some((value, rest)) = take_varint(data) else {
                    break;
                };
                data = rest;
                out.push((field, Field::Varint(value)));
            }
            2 => {
                let Some((len, rest)) = take_varint(data) else {
                    break;
                };
                let len = len as usize;
                if rest.len() < len {
                    break;
                }
                out.push((field, Field::Bytes(rest[..len].to_vec())));
                data = &rest[len..];
            }
            5 => {
                if data.len() < 4 {
                    break;
                }
                data = &data[4..];
            }
            1 => {
                if data.len() < 8 {
                    break;
                }
                data = &data[8..];
            }
            _ => break,
        }
    }
    out
}

fn take_varint(data: &[u8]) -> Option<(u64, &[u8])> {
    let mut value = 0u64;
    let mut shift = 0;
    for (index, byte) in data.iter().copied().enumerate() {
        value |= ((byte & 0x7f) as u64) << shift;
        if byte & 0x80 == 0 {
            return Some((value, &data[index + 1..]));
        }
        shift += 7;
        if shift > 63 {
            return None;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairing_request_names_the_service() {
        let frame = message_request();
        let request = fields(&frame).into_iter().find_map(|(field, value)| match value {
            Field::Bytes(bytes) if field == 10 => Some(bytes),
            _ => None,
        });
        let request = request.expect("request");
        let service = fields(&request).into_iter().find_map(|(field, value)| match value {
            Field::Bytes(bytes) if field == 1 => Some(bytes),
            _ => None,
        });
        assert_eq!(service.unwrap(), b"androidtvremote2");
        assert_eq!(field_varint(&frame, 2), Some(200));
    }

    #[test]
    fn key_message_uses_a_short_press() {
        let frame = message_key(224);
        assert_eq!(nested_varint(&frame, 10, 1), Some(224));
        assert_eq!(nested_varint(&frame, 10, 2), Some(3));
    }
}
