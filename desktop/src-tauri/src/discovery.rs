use crate::hub::Hub;
use crate::protocol::parse_advertisement;
use if_addrs::get_if_addrs;
use socket2::{Domain, Protocol, Socket, Type};
use std::collections::HashSet;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;
use tokio::net::UdpSocket;
use tokio::sync::broadcast;

const SEARCH: &[u8] = b"M-SEARCH * HTTP/1.1\r\n\
HOST: 239.255.255.250:1982\r\n\
MAN: \"ssdp:discover\"\r\n\
ST: wifi_bulb\r\n\r\n";

const MCAST: Ipv4Addr = Ipv4Addr::new(239, 255, 255, 250);

/// Yeelight bulbs do not use SSDP port 1900. They listen on UDP 1982 and
/// answer `ST: wifi_bulb`. Search replies come back to our source port.
/// Bulbs also multicast NOTIFY advertisements to 239.255.255.250:1982, which
/// we receive when that port can be bound.
pub async fn run(hub: Hub, mut scan_rx: broadcast::Receiver<()>) {
    loop {
        match open_socket() {
            Ok(sock) => {
                let port = sock.local_addr().map(|addr| addr.port()).unwrap_or(0);
                let passive = port == 1982;
                let ifaces = ipv4_interfaces();
                hub.set_listening(
                    passive,
                    port,
                    ifaces.iter().map(|(name, _)| name.clone()).collect(),
                    None,
                );
                eprintln!(
                    "hearth: listening on udp {port} ({})",
                    if passive {
                        "search + advertisements"
                    } else {
                        "active search only"
                    }
                );
                if let Err(err) = listen(hub.clone(), sock, ifaces, &mut scan_rx).await {
                    hub.set_listening(false, port, Vec::new(), Some(err));
                }
            }
            Err(err) => {
                eprintln!("hearth: discovery socket failed: {err}");
                hub.set_listening(false, 0, Vec::new(), Some(err));
            }
        }

        tokio::select! {
            _ = scan_rx.recv() => {}
            _ = tokio::time::sleep(Duration::from_secs(3)) => {}
        }
    }
}

async fn listen(
    hub: Hub,
    sock: UdpSocket,
    ifaces: Vec<(String, Ipv4Addr)>,
    scan_rx: &mut broadcast::Receiver<()>,
) -> Result<(), String> {
    let mut interval = tokio::time::interval(Duration::from_secs(10));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut sweep = tokio::time::interval(Duration::from_secs(5));
    let mut buf = [0u8; 4096];

    loop {
        tokio::select! {
            _ = scan_rx.recv() => {
                let used = send_search(&sock, &ifaces).await;
                hub.note_scan(used);
            }
            _ = interval.tick() => {
                let used = send_search(&sock, &ifaces).await;
                hub.note_scan(used);
            }
            _ = sweep.tick() => {
                hub.sweep();
            }
            received = sock.recv_from(&mut buf) => {
                let (size, _from) = received.map_err(|err| format!("UDP read failed: {err}"))?;
                let text = String::from_utf8_lossy(&buf[..size]);
                if let Some(ad) = parse_advertisement(&text) {
                    hub.ingest(ad);
                }
            }
        }
    }
}

async fn send_search(sock: &UdpSocket, ifaces: &[(String, Ipv4Addr)]) -> Vec<String> {
    let dest = SocketAddr::from((MCAST, 1982));
    let mut used = Vec::new();
    if ifaces.is_empty() {
        if sock.send_to(SEARCH, dest).await.is_ok() {
            used.push("default".to_string());
        }
        return used;
    }
    for (name, ip) in ifaces {
        let reference = socket2::SockRef::from(sock);
        if reference.set_multicast_if_v4(ip).is_err() {
            continue;
        }
        if sock.send_to(SEARCH, dest).await.is_ok() {
            used.push(name.clone());
        }
    }
    if used.is_empty() && sock.send_to(SEARCH, dest).await.is_ok() {
        used.push("default".to_string());
    }
    used
}

fn open_socket() -> Result<UdpSocket, String> {
    match bind_udp(1982) {
        Ok(sock) => tokio_socket(sock),
        Err(busy) => match bind_udp(0) {
            Ok(sock) => tokio_socket(sock),
            Err(err) => Err(format!(
                "Could not open a UDP socket ({busy}). Fallback also failed ({err})."
            )),
        },
    }
}

fn tokio_socket(sock: std::net::UdpSocket) -> Result<UdpSocket, String> {
    UdpSocket::from_std(sock).map_err(|err| format!("Could not start UDP listener: {err}"))
}

fn bind_udp(port: u16) -> io::Result<std::net::UdpSocket> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    let _ = socket.set_multicast_loop_v4(false);
    socket.set_nonblocking(true)?;
    let addr = SocketAddr::from((Ipv4Addr::UNSPECIFIED, port));
    socket.bind(&addr.into())?;
    if port == 1982 {
        join_groups(&socket, &ipv4_interfaces());
    }
    Ok(std::net::UdpSocket::from(socket))
}

fn join_groups(socket: &Socket, ifaces: &[(String, Ipv4Addr)]) {
    let mut joined = false;
    for (_name, ip) in ifaces {
        if socket.join_multicast_v4(&MCAST, ip).is_ok() {
            joined = true;
        }
    }
    if !joined {
        let _ = socket.join_multicast_v4(&MCAST, &Ipv4Addr::UNSPECIFIED);
    }
}

fn ipv4_interfaces() -> Vec<(String, Ipv4Addr)> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let Ok(list) = get_if_addrs() else {
        return out;
    };
    for iface in list {
        let IpAddr::V4(ip) = iface.addr.ip() else {
            continue;
        };
        if ip.is_loopback() || ip.is_link_local() || ip.is_unspecified() {
            continue;
        }
        if seen.insert(ip) {
            out.push((iface.name, ip));
        }
    }
    out
}
