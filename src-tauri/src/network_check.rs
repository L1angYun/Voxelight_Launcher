use crate::{errors::AppResult, storage::LauncherState};
use chrono::Utc;
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs, UdpSocket},
    sync::{mpsc, Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};
use tauri::State;

const STUN_MAGIC_COOKIE: u32 = 0x2112_A442;
const STUN_BINDING_REQUEST: u16 = 0x0001;
const STUN_BINDING_RESPONSE: u16 = 0x0101;
const ATTR_MAPPED_ADDRESS: u16 = 0x0001;
const ATTR_XOR_MAPPED_ADDRESS: u16 = 0x0020;
const STUN_TIMEOUT: Duration = Duration::from_millis(1200);
const STUN_CHECK_TIMEOUT: Duration = Duration::from_secs(10);
const STUN_ATTEMPTS_PER_ENDPOINT: usize = 2;
const TARGET_DISTINCT_ENDPOINTS: usize = 2;

/// Public STUN servers queried on demand only when the user runs a network check.
pub const STUN_ENDPOINTS: &[(&str, u16)] = &[
    ("stun.cloudflare.com", 3478),
    ("stun.miwifi.com", 3478),
    ("stun.l.google.com", 19302),
    ("stun1.l.google.com", 19302),
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum NatType {
    OpenInternet,
    EndpointIndependent,
    AddressPortDependent,
    BehindNat,
    Unreachable,
    Proxied,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Ipv6Status {
    GlobalPublic,
    BehindNat6,
    LocalOnly,
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AdviceSeverity {
    Good,
    Info,
    Warn,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkAdvice {
    pub code: String,
    pub severity: AdviceSeverity,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Ipv4Report {
    pub available: bool,
    pub local_ip: Option<String>,
    pub public_ip: Option<String>,
    pub local_port: Option<u16>,
    pub mapped_port: Option<u16>,
    pub probes_succeeded: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub probes_attempted: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolution_failures: Option<usize>,
    pub rtt_ms: Option<u64>,
    /// Whether every STUN server saw the same public IPv4 address, measured
    /// whatever the route (a tunnel included); `None` below two answers.
    pub public_ip_consistent: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Ipv6Report {
    pub status: Ipv6Status,
    pub local_ip: Option<String>,
    pub public_ip: Option<String>,
    pub mapped_port: Option<u16>,
    pub probes_succeeded: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub probes_attempted: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolution_failures: Option<usize>,
    pub rtt_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkCheckReport {
    pub checked_at: String,
    pub ipv4: Ipv4Report,
    pub ipv6: Ipv6Report,
    pub nat_type: NatType,
    pub cgnat_suspected: bool,
    pub direct_connect_ipv4: Option<String>,
    pub direct_connect_ipv6: Option<String>,
    pub stun_hosts_queried: Vec<String>,
    pub advice: Vec<NetworkAdvice>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ProbeObservation {
    host: String,
    mapped: SocketAddr,
    rtt_ms: u64,
}

/// Build an RFC 5389 Binding Request (20-byte header, no attributes).
pub fn build_binding_request(tx_id: &[u8; 12]) -> [u8; 20] {
    let mut packet = [0u8; 20];
    packet[0..2].copy_from_slice(&STUN_BINDING_REQUEST.to_be_bytes());
    packet[2..4].copy_from_slice(&0u16.to_be_bytes());
    packet[4..8].copy_from_slice(&STUN_MAGIC_COOKIE.to_be_bytes());
    packet[8..20].copy_from_slice(tx_id);
    packet
}

/// Parse an RFC 5389 Binding Success Response and return the reflected transport address.
/// Prefers `XOR-MAPPED-ADDRESS` (0x0020) over `MAPPED-ADDRESS` (0x0001).
pub fn parse_binding_response(packet: &[u8], expected_tx: &[u8; 12]) -> Option<SocketAddr> {
    if packet.len() < 20 {
        return None;
    }
    let msg_type = u16::from_be_bytes([packet[0], packet[1]]);
    let msg_len = u16::from_be_bytes([packet[2], packet[3]]) as usize;
    let cookie = u32::from_be_bytes([packet[4], packet[5], packet[6], packet[7]]);
    if msg_type != STUN_BINDING_RESPONSE
        || cookie != STUN_MAGIC_COOKIE
        || &packet[8..20] != expected_tx
        || msg_len % 4 != 0
        || 20 + msg_len > packet.len()
    {
        return None;
    }

    let cookie_bytes = STUN_MAGIC_COOKIE.to_be_bytes();
    let mut xor_mapped: Option<SocketAddr> = None;
    let mut plain_mapped: Option<SocketAddr> = None;
    let mut offset = 20usize;
    let end = 20 + msg_len;

    while offset + 4 <= end {
        let attr_type = u16::from_be_bytes([packet[offset], packet[offset + 1]]);
        let attr_len = u16::from_be_bytes([packet[offset + 2], packet[offset + 3]]) as usize;
        offset += 4;
        if offset + attr_len > end {
            break;
        }
        let value = &packet[offset..offset + attr_len];
        if attr_type == ATTR_XOR_MAPPED_ADDRESS {
            if let Some(addr) = decode_address_attr(value, true, &cookie_bytes, expected_tx) {
                xor_mapped = Some(addr);
            }
        } else if attr_type == ATTR_MAPPED_ADDRESS && plain_mapped.is_none() {
            plain_mapped = decode_address_attr(value, false, &cookie_bytes, expected_tx);
        }
        let padded = (attr_len + 3) & !3;
        offset = offset.saturating_add(padded);
    }

    xor_mapped.or(plain_mapped)
}

fn decode_address_attr(
    value: &[u8],
    xored: bool,
    cookie_bytes: &[u8; 4],
    tx_id: &[u8; 12],
) -> Option<SocketAddr> {
    if value.len() < 4 {
        return None;
    }
    let family = value[1];
    let raw_port = u16::from_be_bytes([value[2], value[3]]);
    let port = if xored {
        raw_port ^ (STUN_MAGIC_COOKIE >> 16) as u16
    } else {
        raw_port
    };
    match family {
        0x01 if value.len() >= 8 => {
            let mut octets = [value[4], value[5], value[6], value[7]];
            if xored {
                for i in 0..4 {
                    octets[i] ^= cookie_bytes[i];
                }
            }
            Some(SocketAddr::new(IpAddr::V4(Ipv4Addr::from(octets)), port))
        }
        0x02 if value.len() >= 20 => {
            let mut octets = [0u8; 16];
            octets.copy_from_slice(&value[4..20]);
            if xored {
                for i in 0..4 {
                    octets[i] ^= cookie_bytes[i];
                }
                for i in 0..12 {
                    octets[4 + i] ^= tx_id[i];
                }
            }
            Some(SocketAddr::new(IpAddr::V6(Ipv6Addr::from(octets)), port))
        }
        _ => None,
    }
}

pub fn is_cgnat_v4(ip: Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    a == 100 && (64..=127).contains(&b)
}

/// Local proxies in TUN mode commonly use 198.18.0.0/15 as its local
/// route and fake-IP DNS range. Nothing else uses this benchmarking range, so
/// a local route or a STUN host resolving there is a tunnel signal.
///
/// Other common default TUN addresses (172.18.0.1/30, 172.19.0.1)
/// are deliberately not matched: they sit in 172.16.0.0/12, which ordinary
/// office and home LANs, Docker networks and WSL/Hyper-V switches also use.
/// Telling them apart needs the route's adapter type (Wintun) and prefix
/// length, which this check does not read.
pub fn is_tunnel_v4(ip: Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    a == 198 && (b == 18 || b == 19)
}

pub fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_documentation()
        || is_cgnat_v4(ip)
        // "This network" 0.0.0.0/8
        || a == 0
        // IETF protocol assignments 192.0.0.0/24
        || (a == 192 && b == 0 && c == 0)
        // Deprecated 6to4 relay anycast 192.88.99.0/24
        || (a == 192 && b == 88 && c == 99)
        // Benchmarking 198.18.0.0/15 (also the TUN route range above)
        || is_tunnel_v4(ip)
        // Reserved 240.0.0.0/4 (includes limited broadcast)
        || a >= 240)
}

pub fn is_global_unicast_v6(ip: Ipv6Addr) -> bool {
    let [a, b, ..] = ip.segments();
    // Exclude special-purpose assignments and documentation within 2000::/3.
    (a & 0xe000) == 0x2000
        && !(a == 0x2001 && (b < 0x0200 || b == 0x0db8))
        && a != 0x2002
        && !(a == 0x3fff && (b & 0xf000) == 0)
}

fn detect_local_ipv4() -> Option<Ipv4Addr> {
    for target in ["1.1.1.1:53", "223.5.5.5:53"] {
        if let Ok(socket) = UdpSocket::bind("0.0.0.0:0") {
            if socket.connect(target).is_ok() {
                if let Ok(SocketAddr::V4(local)) = socket.local_addr() {
                    let ip = *local.ip();
                    if !ip.is_unspecified() && !ip.is_loopback() {
                        return Some(ip);
                    }
                }
            }
        }
    }
    None
}

fn detect_local_ipv6() -> Option<Ipv6Addr> {
    for target in ["[2606:4700:4700::1111]:53", "[2400:3200::1]:53"] {
        if let Ok(socket) = UdpSocket::bind("[::]:0") {
            if socket.connect(target).is_ok() {
                if let Ok(SocketAddr::V6(local)) = socket.local_addr() {
                    let ip = *local.ip();
                    if !ip.is_unspecified() && !ip.is_loopback() {
                        return Some(ip);
                    }
                }
            }
        }
    }
    None
}

fn new_transaction_id() -> [u8; 12] {
    let bytes = *uuid::Uuid::new_v4().as_bytes();
    let mut tx = [0u8; 12];
    tx.copy_from_slice(&bytes[..12]);
    tx
}

#[derive(Default)]
struct ProbeResult {
    sent: bool,
    response: Option<(SocketAddr, u64)>,
}

fn probe_endpoint(socket: &UdpSocket, remote: SocketAddr, deadline: Instant) -> ProbeResult {
    let mut result = ProbeResult::default();
    let mut buf = [0u8; 512];
    for _ in 0..STUN_ATTEMPTS_PER_ENDPOINT {
        let tx = new_transaction_id();
        let req = build_binding_request(&tx);
        let started = Instant::now();
        let attempt_end = deadline.min(started + STUN_TIMEOUT);
        let remaining = attempt_end.saturating_duration_since(started);
        if remaining.is_zero() || socket.set_write_timeout(Some(remaining)).is_err()
            || socket.send_to(&req, remote).ok() != Some(req.len())
        {
            break;
        }
        result.sent = true;
        // Stale packets must not restart the receive timeout.
        loop {
            let remaining = attempt_end.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            if socket.set_read_timeout(Some(remaining)).is_err() {
                return result;
            }
            match socket.recv_from(&mut buf) {
                Ok((len, _from)) => {
                    if let Some(mapped) = parse_binding_response(&buf[..len], &tx) {
                        let rtt = started.elapsed().as_millis().min(u64::MAX as u128) as u64;
                        result.response = Some((mapped, rtt));
                        return result;
                    }
                }
                Err(_) => break,
            }
        }
    }
    result
}

fn resolved_contains_tunnel_v4(addrs: impl IntoIterator<Item = SocketAddr>) -> bool {
    addrs.into_iter().any(|addr| match addr.ip() {
        IpAddr::V4(ip) => is_tunnel_v4(ip),
        IpAddr::V6(_) => false,
    })
}

/// What one address family's STUN probes saw.
#[derive(Default)]
struct FamilyProbes {
    local_port: Option<u16>,
    observations: Vec<ProbeObservation>,
    queried_hosts: Vec<String>,
    resolution_failures: usize,
    /// A STUN host resolved into the fake-IP range (IPv4 probes only).
    tunnel_resolved: bool,
}

fn resolve_stun_before(
    host: &'static str,
    deadline: Instant,
    lookup: impl FnOnce() -> Option<Vec<SocketAddr>> + Send + 'static,
) -> Option<Vec<SocketAddr>> {
    // A system DNS lookup cannot be interrupted when the check times out.
    static ACTIVE: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
    struct Lookup(&'static str);
    impl Drop for Lookup {
        fn drop(&mut self) {
            if let Ok(mut active) = ACTIVE.lock() {
                active.retain(|&host| host != self.0);
            }
        }
    }

    {
        let mut active = ACTIVE.lock().ok()?;
        if Instant::now() >= deadline || active.contains(&host) {
            return None;
        }
        active.push(host);
    }
    let guard = Lookup(host);
    let (send, receive) = mpsc::channel();
    std::thread::Builder::new().spawn(move || {
        let addresses = lookup();
        drop(guard);
        let _ = send.send(addresses);
    }).ok()?;
    receive.recv_timeout(deadline.saturating_duration_since(Instant::now())).ok()?
}

fn run_family_probes_with(
    want_v6: bool,
    endpoints: &[(&'static str, u16)],
    deadline: Instant,
    resolve: impl Fn(&'static str, u16) -> Option<Vec<SocketAddr>>,
    probe: impl Fn(&UdpSocket, SocketAddr, Instant) -> ProbeResult,
) -> FamilyProbes {
    let bind_addr = if want_v6 { "[::]:0" } else { "0.0.0.0:0" };
    let Ok(socket) = UdpSocket::bind(bind_addr) else {
        return FamilyProbes::default();
    };
    let local_port = socket.local_addr().ok().map(|addr| addr.port());

    let mut observations = Vec::new();
    let mut queried_hosts = Vec::new();
    let mut seen_remote_ips = HashSet::new();
    let mut tunnel_resolved = false;
    let mut resolution_failures = 0;

    'outer: for &(host, port) in endpoints {
        if Instant::now() >= deadline {
            break;
        }
        let Some(resolved) = resolve(host, port) else {
            resolution_failures += 1;
            continue;
        };
        if !resolved.iter().any(|addr| addr.is_ipv6() == want_v6) {
            resolution_failures += 1;
            continue;
        }
        // Fake-IP DNS in TUN mode resolves STUN hostnames to 198.18.0.0/15.
        if !want_v6 && resolved_contains_tunnel_v4(resolved.iter().copied()) {
            tunnel_resolved = true;
        }
        // An address counts as seen only once it is asked: one skipped after an
        // earlier answer stays available to a later host that resolves to it.
        let mut candidates: Vec<SocketAddr> = Vec::new();
        for addr in resolved.into_iter().filter(|addr| addr.is_ipv6() == want_v6) {
            if candidates.len() == 2 {
                break;
            }
            if !seen_remote_ips.contains(&addr.ip()) && !candidates.iter().any(|seen| seen.ip() == addr.ip()) {
                candidates.push(addr);
            }
        }
        if candidates.is_empty() {
            continue;
        }
        let endpoint_label = format!("{host}:{port}");
        for remote in candidates {
            if Instant::now() >= deadline {
                break 'outer;
            }
            seen_remote_ips.insert(remote.ip());
            let result = probe(&socket, remote, deadline);
            if result.sent && !queried_hosts.contains(&endpoint_label) {
                queried_hosts.push(endpoint_label.clone());
            }
            if let Some((mapped, rtt_ms)) = result.response {
                if mapped.is_ipv6() == want_v6 {
                    observations.push(ProbeObservation {
                        host: endpoint_label.clone(),
                        mapped,
                        rtt_ms,
                    });
                    if observations.len() >= TARGET_DISTINCT_ENDPOINTS {
                        break 'outer;
                    }
                    // Move to next distinct STUN host so mapping comparison spans different servers.
                    break;
                }
            }
        }
    }

    FamilyProbes {
        local_port,
        observations,
        queried_hosts,
        resolution_failures,
        tunnel_resolved,
    }
}

fn classify_ipv4_nat(
    local_ip: Option<Ipv4Addr>,
    local_port: Option<u16>,
    observations: &[ProbeObservation],
) -> (NatType, bool) {
    let cgnat_suspected = local_ip.is_some_and(is_cgnat_v4)
        || observations.iter().any(|o| matches!(o.mapped.ip(), IpAddr::V4(ip) if is_cgnat_v4(ip)));
    let Some(first) = observations.first() else {
        return (NatType::Unreachable, cgnat_suspected);
    };
    let first_v4 = match first.mapped {
        SocketAddr::V4(addr) => addr,
        SocketAddr::V6(_) => return (NatType::Unreachable, cgnat_suspected),
    };

    if observations.iter().any(|probe| probe.mapped != first.mapped) {
        return (NatType::AddressPortDependent, cgnat_suspected);
    }

    if let (Some(local), Some(port)) = (local_ip, local_port) {
        if *first_v4.ip() == local && first_v4.port() == port && is_public_v4(local) {
            return (NatType::OpenInternet, false);
        }
    }

    if observations.len() >= 2 {
        (NatType::EndpointIndependent, cgnat_suspected)
    } else {
        (NatType::BehindNat, cgnat_suspected)
    }
}

fn classify_ipv6(
    local_ip: Option<Ipv6Addr>,
    local_port: Option<u16>,
    observations: &[ProbeObservation],
) -> Ipv6Status {
    if let Some(first) = observations.first() {
        if let SocketAddr::V6(mapped) = first.mapped {
            if let (Some(local), Some(port)) = (local_ip, local_port) {
                if is_global_unicast_v6(local)
                    && *mapped.ip() == local
                    && mapped.port() == port
                    && observations.iter().all(|probe| probe.mapped == first.mapped)
                {
                    return Ipv6Status::GlobalPublic;
                }
            }
            if is_global_unicast_v6(*mapped.ip()) {
                return Ipv6Status::BehindNat6;
            }
        }
    }
    if local_ip.is_some() {
        Ipv6Status::LocalOnly
    } else {
        Ipv6Status::Unavailable
    }
}

fn build_advice(
    nat_type: &NatType,
    cgnat_suspected: bool,
    mixed_egress: bool,
    ipv6_status: &Ipv6Status,
    custom_proxy_enabled: bool,
) -> Vec<NetworkAdvice> {
    let mut advice = Vec::new();
    match ipv6_status {
        Ipv6Status::GlobalPublic => advice.push(NetworkAdvice {
            code: "ipv6DirectReady".into(),
            severity: AdviceSeverity::Good,
        }),
        Ipv6Status::BehindNat6 => advice.push(NetworkAdvice {
            code: "ipv6BehindNat".into(),
            severity: AdviceSeverity::Info,
        }),
        Ipv6Status::LocalOnly | Ipv6Status::Unavailable => advice.push(NetworkAdvice {
            code: "ipv6Unavailable".into(),
            severity: AdviceSeverity::Info,
        }),
    }

    match nat_type {
        NatType::OpenInternet => advice.push(NetworkAdvice {
            code: "ipv4OpenDirect".into(),
            severity: AdviceSeverity::Good,
        }),
        NatType::EndpointIndependent => advice.push(NetworkAdvice {
            code: "ipv4ConeForward".into(),
            severity: AdviceSeverity::Info,
        }),
        NatType::AddressPortDependent => advice.push(NetworkAdvice {
            code: "ipv4SymmetricWarn".into(),
            severity: AdviceSeverity::Warn,
        }),
        NatType::BehindNat => advice.push(NetworkAdvice {
            code: "ipv4BehindNatSingleProbe".into(),
            severity: AdviceSeverity::Info,
        }),
        NatType::Unreachable => advice.push(NetworkAdvice {
            code: "ipv4Unavailable".into(),
            severity: AdviceSeverity::Warn,
        }),
        NatType::Proxied => advice.push(NetworkAdvice {
            code: "ipv4TunnelDetected".into(),
            severity: AdviceSeverity::Warn,
        }),
    }

    if mixed_egress {
        advice.push(NetworkAdvice {
            code: "ipv4MixedEgress".into(),
            severity: AdviceSeverity::Info,
        });
    }

    if cgnat_suspected {
        advice.push(NetworkAdvice {
            code: "ipv4CgnatDetected".into(),
            severity: AdviceSeverity::Warn,
        });
    }

    if custom_proxy_enabled {
        advice.push(NetworkAdvice {
            code: "proxyDirectUdpNote".into(),
            severity: AdviceSeverity::Info,
        });
    }

    advice
}

/// Whether the STUN servers saw different public IPv4 addresses. A proxy that
/// routes only some servers causes this, but so do dual-WAN and load-balancing
/// routers and carrier NATs that pool addresses per destination, so on its own
/// it is not a tunnel signal. Different ports on one IP are ordinary symmetric
/// NAT.
fn has_mixed_mapped_ipv4_ips(observations: &[ProbeObservation]) -> bool {
    let mut first_ip: Option<Ipv4Addr> = None;
    for observation in observations {
        let SocketAddr::V4(mapped) = observation.mapped else {
            continue;
        };
        let ip = *mapped.ip();
        match first_ip {
            Some(previous) if previous != ip => return true,
            Some(_) => {}
            None => first_ip = Some(ip),
        }
    }
    false
}

fn assemble_report(
    local_v4: Option<Ipv4Addr>,
    local_port_v4: Option<u16>,
    v4_obs: Vec<ProbeObservation>,
    local_v6: Option<Ipv6Addr>,
    local_port_v6: Option<u16>,
    v6_obs: Vec<ProbeObservation>,
    mut stun_hosts_queried: Vec<String>,
    tunnel_resolved: bool,
    custom_proxy_enabled: bool,
) -> NetworkCheckReport {
    let (mut nat_type, cgnat_suspected) = classify_ipv4_nat(local_v4, local_port_v4, &v4_obs);
    let tunnel_detected = local_v4.is_some_and(is_tunnel_v4) || tunnel_resolved;
    if tunnel_detected {
        // The IPv4 reflection is a proxy exit (or the route is a local TUN),
        // so neither advertised direct-connect address nor NAT-type advice
        // describes a reachable direct path.
        nat_type = NatType::Proxied;
    }
    // Without a tunnel signal, different egress IPs keep the classification
    // (address-dependent, so no direct-connect address is offered) and only
    // add a note about what can cause them.
    let mixed_egress = !tunnel_detected && has_mixed_mapped_ipv4_ips(&v4_obs);
    let ipv6_status = classify_ipv6(local_v6, local_port_v6, &v6_obs);

    let v4_first = v4_obs.first();
    let v4_public_ip = v4_first.map(|o| o.mapped.ip().to_string());
    let v4_mapped_port = v4_first.map(|o| o.mapped.port());
    let v4_rtt = v4_obs.iter().map(|o| o.rtt_ms).min();

    let v6_first = v6_obs.first();
    let v6_public_ip = v6_first.map(|o| o.mapped.ip().to_string());
    let v6_mapped_port = v6_first.map(|o| o.mapped.port());
    let v6_rtt = v6_obs.iter().map(|o| o.rtt_ms).min();

    let direct_connect_ipv4 = match (&nat_type, v4_first.map(|o| o.mapped.ip())) {
        (NatType::OpenInternet | NatType::EndpointIndependent, Some(IpAddr::V4(ip)))
            if !cgnat_suspected && !mixed_egress && is_public_v4(ip) => {
            Some(format!("{ip}:25565"))
        }
        _ => None,
    };
    let direct_connect_ipv6 = match (&ipv6_status, &v6_public_ip) {
        (Ipv6Status::GlobalPublic, Some(ip)) => Some(format!("[{ip}]:25565")),
        _ => None,
    };

    let mut seen = HashSet::new();
    stun_hosts_queried.retain(|host| seen.insert(host.clone()));

    let advice = build_advice(
        &nat_type,
        cgnat_suspected,
        mixed_egress,
        &ipv6_status,
        custom_proxy_enabled,
    );

    NetworkCheckReport {
        checked_at: Utc::now().to_rfc3339(),
        ipv4: Ipv4Report {
            available: !v4_obs.is_empty(),
            local_ip: local_v4.map(|ip| ip.to_string()),
            public_ip: v4_public_ip,
            local_port: local_port_v4,
            mapped_port: v4_mapped_port,
            probes_succeeded: v4_obs.len(),
            probes_attempted: None,
            resolution_failures: None,
            rtt_ms: v4_rtt,
            public_ip_consistent: (v4_obs.len() >= 2).then(|| !has_mixed_mapped_ipv4_ips(&v4_obs)),
        },
        ipv6: Ipv6Report {
            status: ipv6_status,
            local_ip: local_v6.map(|ip| ip.to_string()),
            public_ip: v6_public_ip,
            mapped_port: v6_mapped_port,
            probes_succeeded: v6_obs.len(),
            probes_attempted: None,
            resolution_failures: None,
            rtt_ms: v6_rtt,
        },
        nat_type,
        cgnat_suspected,
        direct_connect_ipv4,
        direct_connect_ipv6,
        stun_hosts_queried,
        advice,
    }
}

pub(crate) fn run_network_check_blocking(custom_proxy_enabled: bool) -> NetworkCheckReport {
    let deadline = Instant::now() + STUN_CHECK_TIMEOUT;
    let addresses: HashMap<_, _> = STUN_ENDPOINTS.iter()
        .map(|&endpoint| (endpoint, OnceLock::new()))
        .collect();
    run_network_check_with(
        detect_local_ipv4(),
        detect_local_ipv6(),
        |want_v6| run_family_probes_with(
            want_v6,
            STUN_ENDPOINTS,
            deadline,
            |host, port| addresses[&(host, port)].get_or_init(|| {
                resolve_stun_before(host, deadline.min(Instant::now() + STUN_TIMEOUT), move || {
                    (host, port).to_socket_addrs().ok().map(Iterator::collect)
                })
            }).clone(),
            probe_endpoint,
        ),
        custom_proxy_enabled,
    )
}

fn run_network_check_with(
    local_v4: Option<Ipv4Addr>,
    local_v6: Option<Ipv6Addr>,
    probes: impl Fn(bool) -> FamilyProbes + Sync,
    custom_proxy_enabled: bool,
) -> NetworkCheckReport {
    let (v4, v6) = std::thread::scope(|scope| {
        let h4 = scope.spawn(|| probes(false));
        let h6 = scope.spawn(|| probes(true));
        (h4.join().unwrap_or_default(), h6.join().unwrap_or_default())
    });
    let attempted_v4 = v4.queried_hosts.len();
    let attempted_v6 = v6.queried_hosts.len();
    let mut hosts = v4.queried_hosts;
    hosts.extend(v6.queried_hosts);
    let mut report = assemble_report(
        local_v4,
        v4.local_port,
        v4.observations,
        local_v6,
        v6.local_port,
        v6.observations,
        hosts,
        v4.tunnel_resolved,
        custom_proxy_enabled,
    );
    report.ipv4.probes_attempted = Some(attempted_v4);
    report.ipv6.probes_attempted = Some(attempted_v6);
    report.ipv4.resolution_failures = Some(v4.resolution_failures);
    report.ipv6.resolution_failures = Some(v6.resolution_failures);
    report
}

#[tauri::command]
pub async fn check_network_environment(
    state: State<'_, Arc<LauncherState>>,
) -> AppResult<NetworkCheckReport> {
    let custom_proxy_enabled = state
        .snapshot()
        .map(|data| data.config.proxy_mode.eq_ignore_ascii_case("custom"))
        .unwrap_or(false);
    let report =
        tokio::task::spawn_blocking(move || run_network_check_blocking(custom_proxy_enabled))
            .await
            .map_err(|error| format!("网络检测任务意外中止：{error}"))?;
    Ok(report)
}

#[cfg(test)]
mod tests;
