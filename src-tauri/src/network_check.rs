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
mod tests {
    use super::*;
    use std::net::{SocketAddrV4, SocketAddrV6};

    fn build_xor_mapped_v4_response(tx: &[u8; 12], ip: Ipv4Addr, port: u16) -> Vec<u8> {
        let mut pkt = Vec::new();
        pkt.extend_from_slice(&STUN_BINDING_RESPONSE.to_be_bytes());
        pkt.extend_from_slice(&12u16.to_be_bytes()); // 4 attr header + 8 value
        pkt.extend_from_slice(&STUN_MAGIC_COOKIE.to_be_bytes());
        pkt.extend_from_slice(tx);
        pkt.extend_from_slice(&ATTR_XOR_MAPPED_ADDRESS.to_be_bytes());
        pkt.extend_from_slice(&8u16.to_be_bytes());
        pkt.push(0x00);
        pkt.push(0x01); // IPv4
        let xport = port ^ (STUN_MAGIC_COOKIE >> 16) as u16;
        pkt.extend_from_slice(&xport.to_be_bytes());
        let cookie = STUN_MAGIC_COOKIE.to_be_bytes();
        let octets = ip.octets();
        for i in 0..4 {
            pkt.push(octets[i] ^ cookie[i]);
        }
        pkt
    }

    fn build_xor_mapped_v6_response(tx: &[u8; 12], ip: Ipv6Addr, port: u16) -> Vec<u8> {
        let mut pkt = Vec::new();
        pkt.extend_from_slice(&STUN_BINDING_RESPONSE.to_be_bytes());
        pkt.extend_from_slice(&24u16.to_be_bytes()); // 4 attr header + 20 value
        pkt.extend_from_slice(&STUN_MAGIC_COOKIE.to_be_bytes());
        pkt.extend_from_slice(tx);
        pkt.extend_from_slice(&ATTR_XOR_MAPPED_ADDRESS.to_be_bytes());
        pkt.extend_from_slice(&20u16.to_be_bytes());
        pkt.push(0x00);
        pkt.push(0x02); // IPv6
        let xport = port ^ (STUN_MAGIC_COOKIE >> 16) as u16;
        pkt.extend_from_slice(&xport.to_be_bytes());
        let cookie = STUN_MAGIC_COOKIE.to_be_bytes();
        let octets = ip.octets();
        for i in 0..4 {
            pkt.push(octets[i] ^ cookie[i]);
        }
        for i in 0..12 {
            pkt.push(octets[4 + i] ^ tx[i]);
        }
        pkt
    }

    #[test]
    fn stun_binding_request_and_response_roundtrip_v4_and_v6() {
        let tx = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];
        let req = build_binding_request(&tx);
        assert_eq!(req.len(), 20);
        assert_eq!(&req[0..2], &STUN_BINDING_REQUEST.to_be_bytes());
        assert_eq!(&req[4..8], &STUN_MAGIC_COOKIE.to_be_bytes());
        assert_eq!(&req[8..20], &tx);

        let v4_ip = Ipv4Addr::new(198, 51, 100, 42);
        let resp_v4 = build_xor_mapped_v4_response(&tx, v4_ip, 51234);
        assert_eq!(
            parse_binding_response(&resp_v4, &tx),
            Some(SocketAddr::V4(SocketAddrV4::new(v4_ip, 51234)))
        );

        let v6_ip: Ipv6Addr = "2001:4860:4860::8888".parse().unwrap();
        let resp_v6 = build_xor_mapped_v6_response(&tx, v6_ip, 60001);
        assert_eq!(
            parse_binding_response(&resp_v6, &tx),
            Some(SocketAddr::V6(SocketAddrV6::new(v6_ip, 60001, 0, 0)))
        );

        // Wrong transaction ID or truncated packet must be rejected.
        let wrong_tx = [0u8; 12];
        assert_eq!(parse_binding_response(&resp_v4, &wrong_tx), None);
        assert_eq!(parse_binding_response(&resp_v4[..19], &tx), None);
    }

    #[test]
    fn stun_parser_prefers_xor_mapped_and_falls_back_to_plain_mapped() {
        let tx = [0xAA; 12];
        let plain_ip = Ipv4Addr::new(192, 0, 2, 10);
        let xor_ip = Ipv4Addr::new(198, 51, 100, 77);
        let mut pkt = Vec::new();
        pkt.extend_from_slice(&STUN_BINDING_RESPONSE.to_be_bytes());
        pkt.extend_from_slice(&24u16.to_be_bytes());
        pkt.extend_from_slice(&STUN_MAGIC_COOKIE.to_be_bytes());
        pkt.extend_from_slice(&tx);
        // Plain MAPPED-ADDRESS first
        pkt.extend_from_slice(&ATTR_MAPPED_ADDRESS.to_be_bytes());
        pkt.extend_from_slice(&8u16.to_be_bytes());
        pkt.extend_from_slice(&[0x00, 0x01]);
        pkt.extend_from_slice(&40000u16.to_be_bytes());
        pkt.extend_from_slice(&plain_ip.octets());
        // Plain-only packet decodes plain IP
        let mut plain_only = pkt.clone();
        plain_only[2..4].copy_from_slice(&12u16.to_be_bytes());
        assert_eq!(
            parse_binding_response(&plain_only, &tx),
            Some(SocketAddr::V4(SocketAddrV4::new(plain_ip, 40000)))
        );
        // Append XOR-MAPPED-ADDRESS; parser must prefer it.
        pkt.extend_from_slice(&ATTR_XOR_MAPPED_ADDRESS.to_be_bytes());
        pkt.extend_from_slice(&8u16.to_be_bytes());
        pkt.extend_from_slice(&[0x00, 0x01]);
        pkt.extend_from_slice(&(40001u16 ^ (STUN_MAGIC_COOKIE >> 16) as u16).to_be_bytes());
        let cookie = STUN_MAGIC_COOKIE.to_be_bytes();
        for i in 0..4 {
            pkt.push(xor_ip.octets()[i] ^ cookie[i]);
        }
        assert_eq!(
            parse_binding_response(&pkt, &tx),
            Some(SocketAddr::V4(SocketAddrV4::new(xor_ip, 40001)))
        );
    }

    #[test]
    fn classifies_nat_types_and_cgnat_accurately() {
        assert!(!is_public_v4(Ipv4Addr::new(198, 51, 100, 9)));
        let pub_ip = Ipv4Addr::new(1, 1, 1, 1);
        assert!(is_public_v4(pub_ip));
        let obs_a = ProbeObservation {
            host: "a".into(),
            mapped: SocketAddr::new(IpAddr::V4(pub_ip), 50000),
            rtt_ms: 15,
        };
        let obs_b_same = ProbeObservation {
            host: "b".into(),
            mapped: SocketAddr::new(IpAddr::V4(pub_ip), 50000),
            rtt_ms: 20,
        };
        let obs_b_diff_port = ProbeObservation {
            host: "b".into(),
            mapped: SocketAddr::new(IpAddr::V4(pub_ip), 50001),
            rtt_ms: 20,
        };

        assert_eq!(
            classify_ipv4_nat(Some(pub_ip), Some(50000), &[obs_a.clone(), obs_b_same.clone()]),
            (NatType::OpenInternet, false)
        );
        assert_eq!(
            classify_ipv4_nat(
                Some(Ipv4Addr::new(192, 168, 1, 20)),
                Some(50000),
                &[obs_a.clone(), obs_b_same.clone()]
            ),
            (NatType::EndpointIndependent, false)
        );
        assert_eq!(
            classify_ipv4_nat(
                Some(Ipv4Addr::new(192, 168, 1, 20)),
                Some(50000),
                &[obs_a.clone(), obs_b_diff_port]
            ),
            (NatType::AddressPortDependent, false)
        );
        assert_eq!(
            classify_ipv4_nat(
                Some(Ipv4Addr::new(100, 64, 0, 5)),
                Some(50000),
                &[obs_a.clone(), obs_b_same]
            ),
            (NatType::EndpointIndependent, true)
        );
        assert_eq!(
            classify_ipv4_nat(Some(Ipv4Addr::new(192, 168, 1, 20)), Some(50000), &[obs_a]),
            (NatType::BehindNat, false)
        );
        assert_eq!(
            classify_ipv4_nat(Some(Ipv4Addr::new(192, 168, 1, 20)), Some(50000), &[]),
            (NatType::Unreachable, false)
        );
    }

    #[test]
    fn classifies_ipv6_and_assembles_direct_connect_advice() {
        let global_v6: Ipv6Addr = "2409:8a00:1234::42".parse().unwrap();
        let link_local_v6: Ipv6Addr = "fe80::1".parse().unwrap();
        let ula_v6: Ipv6Addr = "fd12:3456::1".parse().unwrap();
        assert!(is_global_unicast_v6(global_v6));
        assert!(!is_global_unicast_v6(link_local_v6));
        assert!(!is_global_unicast_v6(ula_v6));

        let v6_obs = vec![ProbeObservation {
            host: "stun.cloudflare.com:3478".into(),
            mapped: SocketAddr::new(IpAddr::V6(global_v6), 54321),
            rtt_ms: 18,
        }];
        let report = assemble_report(
            Some(Ipv4Addr::new(192, 168, 1, 10)),
            Some(50000),
            vec![
                ProbeObservation {
                    host: "stun.cloudflare.com:3478".into(),
                    mapped: SocketAddr::new(IpAddr::V4(Ipv4Addr::new(198, 51, 100, 2)), 61000),
                    rtt_ms: 25,
                },
                ProbeObservation {
                    host: "stun.miwifi.com:3478".into(),
                    mapped: SocketAddr::new(IpAddr::V4(Ipv4Addr::new(198, 51, 100, 2)), 61001),
                    rtt_ms: 30,
                },
            ],
            Some(global_v6),
            Some(54321),
            v6_obs,
            vec!["stun.cloudflare.com:3478".into(), "stun.miwifi.com:3478".into()],
            false,
            true,
        );

        assert_eq!(report.nat_type, NatType::AddressPortDependent);
        assert_eq!(report.ipv6.status, Ipv6Status::GlobalPublic);
        assert_eq!(report.direct_connect_ipv4, None);
        assert_eq!(
            report.direct_connect_ipv6.as_deref(),
            Some("[2409:8a00:1234::42]:25565")
        );
        let codes: Vec<&str> = report.advice.iter().map(|item| item.code.as_str()).collect();
        assert!(codes.contains(&"ipv6DirectReady"));
        assert!(codes.contains(&"ipv4SymmetricWarn"));
        assert!(codes.contains(&"proxyDirectUdpNote"));
    }

    fn v4_observation(host: &str, octets: [u8; 4], port: u16, rtt_ms: u64) -> ProbeObservation {
        ProbeObservation {
            host: host.into(),
            mapped: SocketAddr::new(IpAddr::V4(Ipv4Addr::from(octets)), port),
            rtt_ms,
        }
    }

    fn advice_codes(report: &NetworkCheckReport) -> Vec<&str> {
        report.advice.iter().map(|item| item.code.as_str()).collect()
    }

    #[test]
    fn reserved_ipv4_ranges_are_not_public() {
        for ip in [
            Ipv4Addr::new(198, 18, 0, 1),
            Ipv4Addr::new(198, 19, 255, 1),
            Ipv4Addr::new(0, 1, 2, 3),
            Ipv4Addr::new(192, 0, 0, 8),
            Ipv4Addr::new(240, 0, 0, 1),
        ] {
            assert!(!is_public_v4(ip), "{ip} must not count as public");
        }
        assert!(is_public_v4(Ipv4Addr::new(1, 1, 1, 1)));

        assert!(is_tunnel_v4(Ipv4Addr::new(198, 18, 0, 1)));
        assert!(is_tunnel_v4(Ipv4Addr::new(198, 19, 255, 255)));
        assert!(!is_tunnel_v4(Ipv4Addr::new(198, 17, 255, 255)));
        assert!(!is_tunnel_v4(Ipv4Addr::new(198, 20, 0, 1)));
    }

    #[test]
    fn tun_local_address_forces_proxied_and_suppresses_direct_ipv4() {
        let report = assemble_report(
            Some(Ipv4Addr::new(198, 18, 0, 1)),
            Some(50000),
            vec![
                v4_observation("stun.cloudflare.com:3478", [203, 0, 113, 9], 40000, 25),
                v4_observation("stun.miwifi.com:3478", [203, 0, 113, 9], 40000, 30),
            ],
            None,
            None,
            Vec::new(),
            Vec::new(),
            false,
            true,
        );

        assert_eq!(report.nat_type, NatType::Proxied);
        assert_eq!(report.direct_connect_ipv4, None);
        assert!(!report.cgnat_suspected);
        let tunnel_advice = report
            .advice
            .iter()
            .find(|item| item.code == "ipv4TunnelDetected")
            .expect("tunnel advice");
        assert_eq!(tunnel_advice.severity, AdviceSeverity::Warn);
        let codes = advice_codes(&report);
        assert!(codes.contains(&"proxyDirectUdpNote"));
        assert!(!codes.contains(&"ipv4ConeForward"));
        assert!(!codes.contains(&"ipv4SymmetricWarn"));
        assert!(!codes.contains(&"ipv4BehindNatSingleProbe"));
        assert!(!codes.contains(&"ipv4Unavailable"));
    }

    #[test]
    fn direct_ipv4_requires_consistent_public_mappings_even_when_local_matches() {
        let local = [1, 1, 1, 1];
        let probe = |ip, port| v4_observation("fixture", ip, port, 10);
        let report = |obs| assemble_report(
            Some(Ipv4Addr::from(local)), Some(50000), obs, None, None, vec![], vec![], false, false,
        );
        for last in [probe([8, 8, 8, 8], 50000), probe(local, 50001)] {
            let result = report(vec![probe(local, 50000), probe(local, 50000), last]);
            assert_eq!(result.nat_type, NatType::AddressPortDependent);
            assert_eq!(result.direct_connect_ipv4, None);
            assert!(!advice_codes(&result).contains(&"ipv4OpenDirect"));
        }
        let private = probe([10, 0, 0, 1], 50000);
        assert_eq!(report(vec![private.clone(), private]).direct_connect_ipv4, None);
    }

    #[test]
    fn nonpublic_reflections_are_never_offered_and_mapped_cgnat_is_reported() {
        for ip in [
            [10, 0, 0, 1], [100, 64, 0, 1], [100, 127, 255, 254], [169, 254, 10, 9],
            [192, 88, 99, 1], [198, 51, 100, 9], [198, 18, 1, 2], [240, 0, 0, 1],
        ] {
            let report = assemble_report(
                Some(Ipv4Addr::new(192, 168, 1, 10)), Some(50000),
                vec![v4_observation("a", ip, 50000, 10), v4_observation("b", ip, 50000, 20)],
                None, None, vec![], vec![], false, false,
            );
            assert_eq!(report.direct_connect_ipv4, None, "{ip:?}");
            assert_eq!(report.cgnat_suspected, ip[0] == 100);
            assert_eq!(advice_codes(&report).contains(&"ipv4CgnatDetected"), ip[0] == 100);
        }
        for ip in ["fe80::1", "fc00::1", "2001:db8::1", "3fff:123::1", "2001:2::1", "fec0::1"] {
            let ip = ip.parse().unwrap();
            let observation = ProbeObservation {
                host: "a".into(), mapped: SocketAddr::new(IpAddr::V6(ip), 50000), rtt_ms: 10,
            };
            let report = assemble_report(None, None, vec![], Some(ip), None, vec![observation], vec![], false, false);
            assert_eq!(report.direct_connect_ipv6, None, "{ip}");
        }
    }

    #[test]
    fn conflicting_public_ipv6_addresses_suppress_direct_advice() {
        let local = "2409:8a00:1234::42".parse().unwrap();
        let observations = [local, "2409:8a00:1234::43".parse().unwrap()].map(|ip| ProbeObservation {
            host: "fixture".into(), mapped: SocketAddr::new(IpAddr::V6(ip), 50000), rtt_ms: 10,
        });
        let result = assemble_report(None, None, vec![], Some(local), None, observations.into(), vec![], false, false);
        assert_eq!(result.direct_connect_ipv6, None);
        assert!(!advice_codes(&result).contains(&"ipv6DirectReady"));
    }

    #[test]
    fn audit_b_ipv6_nat66_changed_port_is_not_global_public() {
        let local: Ipv6Addr = "2409:8a00:1234::42".parse().unwrap();
        let run = |mapped_port: u16| {
            run_network_check_with(None, Some(local), move |want_v6: bool| {
                if !want_v6 {
                    return FamilyProbes::default();
                }
                let observation = ProbeObservation {
                    host: "stun.fixture:3478".into(),
                    mapped: SocketAddr::new(IpAddr::V6(local), mapped_port),
                    rtt_ms: 10,
                };
                FamilyProbes {
                    local_port: Some(40000),
                    observations: vec![observation.clone(), observation],
                    ..FamilyProbes::default()
                }
            }, false)
        };
        let changed_port = run(40001);
        assert_eq!(changed_port.ipv6.status, Ipv6Status::BehindNat6);
        assert_eq!(changed_port.direct_connect_ipv6, None);
        let same_port = run(40000);
        assert_eq!(same_port.ipv6.status, Ipv6Status::GlobalPublic);
        assert_eq!(
            same_port.direct_connect_ipv6.as_deref(),
            Some("[2409:8a00:1234::42]:25565")
        );
    }

    #[test]
    fn mixed_public_ips_without_a_tunnel_signal_stay_address_port_dependent() {
        // A dual-WAN router or a carrier NAT that pools addresses per
        // destination, with no proxy involved.
        let report = assemble_report(
            Some(Ipv4Addr::new(192, 168, 1, 20)),
            Some(50000),
            vec![
                v4_observation("stun.cloudflare.com:3478", [8, 8, 8, 8], 40000, 20),
                v4_observation("stun.miwifi.com:3478", [1, 1, 1, 1], 40001, 25),
            ],
            None,
            None,
            Vec::new(),
            Vec::new(),
            false,
            false,
        );

        assert_eq!(report.nat_type, NatType::AddressPortDependent);
        assert_eq!(report.direct_connect_ipv4, None, "no direct address is offered");
        let codes = advice_codes(&report);
        assert!(codes.contains(&"ipv4SymmetricWarn"));
        let mixed = report
            .advice
            .iter()
            .find(|item| item.code == "ipv4MixedEgress")
            .expect("the differing egress IPs are explained");
        assert_eq!(mixed.severity, AdviceSeverity::Info);
        assert!(!codes.contains(&"ipv4TunnelDetected"));
        assert!(!codes.contains(&"ipv4ConeForward"));
    }

    #[test]
    fn mixed_public_ips_behind_a_tun_route_are_proxied() {
        let report = assemble_report(
            Some(Ipv4Addr::new(198, 18, 0, 1)),
            Some(50000),
            vec![
                v4_observation("stun.cloudflare.com:3478", [8, 8, 8, 8], 40000, 20),
                v4_observation("stun.miwifi.com:3478", [1, 1, 1, 1], 40001, 25),
            ],
            None,
            None,
            Vec::new(),
            Vec::new(),
            false,
            false,
        );

        assert_eq!(report.nat_type, NatType::Proxied);
        assert_eq!(report.direct_connect_ipv4, None);
        let codes = advice_codes(&report);
        assert!(codes.contains(&"ipv4TunnelDetected"));
        assert!(!codes.contains(&"ipv4SymmetricWarn"));
        assert!(!codes.contains(&"ipv4MixedEgress"), "the tunnel advice already covers it");
    }

    #[test]
    fn fake_ip_resolution_alone_marks_a_cone_looking_result_as_proxied() {
        // Fake-IP DNS without a TUN default route: the local address is an
        // ordinary LAN address and both servers see the proxy's one exit.
        let observations = || {
            vec![
                v4_observation("stun.cloudflare.com:3478", [8, 8, 8, 8], 40000, 25),
                v4_observation("stun.miwifi.com:3478", [8, 8, 8, 8], 40000, 30),
            ]
        };
        let report = |tunnel_resolved| {
            assemble_report(
                Some(Ipv4Addr::new(192, 168, 1, 20)),
                Some(50000),
                observations(),
                None,
                None,
                Vec::new(),
                Vec::new(),
                tunnel_resolved,
                false,
            )
        };

        let direct = report(false);
        assert_eq!(direct.nat_type, NatType::EndpointIndependent);
        assert_eq!(direct.direct_connect_ipv4.as_deref(), Some("8.8.8.8:25565"));

        let proxied = report(true);
        assert_eq!(proxied.nat_type, NatType::Proxied);
        assert_eq!(proxied.direct_connect_ipv4, None, "the proxy exit is not offered");
        let codes = advice_codes(&proxied);
        assert!(codes.contains(&"ipv4TunnelDetected"));
        assert!(!codes.contains(&"ipv4ConeForward"));
    }

    /// Probes that answer every STUN server with one fixed mapping, with the
    /// STUN hosts resolving to `resolved`.
    fn scripted_probes(resolved: [u8; 4], want_v6: bool) -> FamilyProbes {
        if want_v6 {
            return FamilyProbes::default();
        }
        run_family_probes_with(
            false,
            &[("stun.one.invalid", 3478), ("stun.two.invalid", 3478)],
            Instant::now() + STUN_CHECK_TIMEOUT,
            |host, port| {
                let last = if host == "stun.one.invalid" { 1 } else { 2 };
                let [a, b, c, _] = resolved;
                Some(vec![SocketAddr::new(IpAddr::V4(Ipv4Addr::new(a, b, c, last)), port)])
            },
            |_, _, _| ProbeResult {
                sent: true,
                response: Some((SocketAddr::new(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 9)), 40000), 20)),
            },
        )
    }

    #[test]
    fn stun_hosts_resolving_into_fake_ips_reach_the_report_as_a_tunnel() {
        let local = Some(Ipv4Addr::new(192, 168, 1, 20));
        let real = run_network_check_with(local, None, |v6| scripted_probes([1, 0, 0, 0], v6), false);
        assert_eq!(real.nat_type, NatType::EndpointIndependent);
        assert_eq!(real.ipv4.probes_succeeded, 2);
        assert_eq!(
            real.stun_hosts_queried,
            vec!["stun.one.invalid:3478".to_owned(), "stun.two.invalid:3478".to_owned()]
        );

        let fake = run_network_check_with(local, None, |v6| scripted_probes([198, 18, 0, 0], v6), false);
        assert_eq!(fake.nat_type, NatType::Proxied);
        assert_eq!(fake.direct_connect_ipv4, None);
        assert!(advice_codes(&fake).contains(&"ipv4TunnelDetected"));
    }

    #[test]
    fn an_address_skipped_after_an_answer_stays_eligible_for_a_later_host() {
        let a: SocketAddr = "203.0.113.1:3478".parse().unwrap();
        let b: SocketAddr = "203.0.113.2:3478".parse().unwrap();
        let probed = Mutex::new(Vec::new());
        let result = run_family_probes_with(
            false,
            &[("first", 3478), ("second", 3478), ("third", 3478)],
            Instant::now() + STUN_CHECK_TIMEOUT,
            |host, _| match host {
                "first" => Some(vec![a, b]),
                "second" => Some(vec![b]),
                _ => None,
            },
            |_, remote, _| {
                probed.lock().unwrap().push(remote);
                ProbeResult {
                    sent: true,
                    response: Some((SocketAddr::new(IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8)), 40000), 10)),
                }
            },
        );
        assert_eq!(*probed.lock().unwrap(), [a, b]);
        assert_eq!(result.observations.len(), 2);
        assert_eq!(classify_ipv4_nat(Some(Ipv4Addr::new(192, 168, 1, 20)), Some(50000), &result.observations).0,
            NatType::EndpointIndependent);
    }

    #[test]
    fn address_consistency_is_reported_on_its_own_even_through_a_tunnel() {
        let consistency = |local: [u8; 4], obs: Vec<ProbeObservation>| {
            let report = assemble_report(Some(Ipv4Addr::from(local)), Some(50000), obs, None, None, vec![], vec![], false, false);
            serde_json::to_value(report).unwrap()["ipv4"]["publicIpConsistent"].clone()
        };
        let mixed = || vec![
            v4_observation("stun.cloudflare.com:3478", [8, 8, 8, 8], 40000, 20),
            v4_observation("stun.miwifi.com:3478", [1, 1, 1, 1], 40001, 25),
        ];
        let same = || vec![
            v4_observation("stun.cloudflare.com:3478", [8, 8, 8, 8], 40000, 20),
            v4_observation("stun.miwifi.com:3478", [8, 8, 8, 8], 40001, 25),
        ];
        for local in [[198, 18, 0, 1], [192, 168, 1, 20]] {
            assert_eq!(consistency(local, mixed()), serde_json::json!(false), "{local:?}");
            assert_eq!(consistency(local, same()), serde_json::json!(true), "{local:?}");
            let one = vec![v4_observation("stun.cloudflare.com:3478", [8, 8, 8, 8], 40000, 20)];
            assert_eq!(consistency(local, one), serde_json::Value::Null, "{local:?}");
            assert_eq!(consistency(local, Vec::new()), serde_json::Value::Null, "{local:?}");
        }
    }

    #[test]
    fn same_ip_different_ports_remains_address_port_dependent() {
        let report = assemble_report(
            Some(Ipv4Addr::new(192, 168, 1, 20)),
            Some(50000),
            vec![
                v4_observation("stun.cloudflare.com:3478", [1, 1, 1, 1], 40000, 20),
                v4_observation("stun.miwifi.com:3478", [1, 1, 1, 1], 40001, 25),
            ],
            None,
            None,
            Vec::new(),
            Vec::new(),
            false,
            false,
        );

        assert_eq!(report.nat_type, NatType::AddressPortDependent);
        assert_eq!(report.direct_connect_ipv4, None);
        let codes = advice_codes(&report);
        assert!(codes.contains(&"ipv4SymmetricWarn"));
        assert!(!codes.contains(&"ipv4TunnelDetected"));
        assert!(!codes.contains(&"ipv4MixedEgress"), "one egress IP is not mixed");
    }

    #[test]
    fn tunnel_resolution_helper_only_flags_ipv4_benchmarking_addresses() {
        let public = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)), 3478);
        let tunnel = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(198, 18, 0, 2)), 3478);
        let v6 = SocketAddr::new(
            IpAddr::V6("2001:4860:4860::8888".parse().unwrap()),
            3478,
        );

        assert!(resolved_contains_tunnel_v4(vec![public, tunnel]));
        assert!(!resolved_contains_tunnel_v4(Vec::new()));
        assert!(!resolved_contains_tunnel_v4(vec![public]));
        assert!(!resolved_contains_tunnel_v4(vec![v6]));
    }

    #[test]
    fn failed_resolution_never_reports_a_stun_request() {
        let report = run_network_check_with(None, None, |v6| {
            if v6 {
                return FamilyProbes::default();
            }
            run_family_probes_with(
                false, STUN_ENDPOINTS, Instant::now() + STUN_CHECK_TIMEOUT,
                |_, _| None, |_, _, _| panic!("no remote address"),
            )
        }, false);
        assert!(report.stun_hosts_queried.is_empty());
        assert_eq!(report.ipv4.probes_attempted, Some(0));
        assert_eq!(report.ipv4.resolution_failures, Some(STUN_ENDPOINTS.len()));
        assert_eq!(report.ipv4.probes_succeeded, 0);
    }

    #[test]
    fn stun_attempts_count_only_sent_hosts_per_family() {
        let report = run_network_check_with(None, None, |v6| {
            if v6 {
                return FamilyProbes {
                    queried_hosts: vec!["timeout:2".into(), "v6:3".into(), "v6:4".into()],
                    ..FamilyProbes::default()
                };
            }
            run_family_probes_with(
                false, &[("unsent", 1), ("timeout", 2), ("reply", 3), ("v6", 4)],
                Instant::now() + STUN_CHECK_TIMEOUT,
                |_, port| Some(match port {
                    4 => vec!["[::1]:4".parse().unwrap()],
                    2 => vec!["127.0.0.2:2".parse().unwrap(), "127.0.0.5:2".parse().unwrap()],
                    _ => vec![SocketAddr::from(([127, 0, 0, port as u8], port))],
                }),
                |_, remote, _| ProbeResult {
                    sent: remote.port() != 1,
                    response: (remote.port() == 3).then_some((remote, 5)),
                },
            )
        }, false);
        assert_eq!(report.stun_hosts_queried, ["timeout:2", "reply:3", "v6:3", "v6:4"]);
        let json = serde_json::to_value(report).unwrap();
        assert_eq!(json["ipv4"]["probesAttempted"], 2);
        assert_eq!(json["ipv4"]["probesSucceeded"], 1);
        assert_eq!(json["ipv4"]["resolutionFailures"], 1);
        assert_eq!(json["ipv6"]["probesAttempted"], 3);
        assert_eq!(json["ipv6"]["probesSucceeded"], 0);
        assert_eq!(json["ipv6"]["resolutionFailures"], 0);
    }

    #[test]
    fn dns_deadline_does_not_spawn_another_resolver_for_a_stalled_host() {
        let (release, wait) = mpsc::channel();
        let (done, finished) = mpsc::channel();
        let start = Instant::now();
        let host = "blocked.invalid";
        let first = resolve_stun_before(host, start + Duration::from_millis(60), move || {
            let _ = wait.recv_timeout(Duration::from_secs(3));
            let _ = done.send(());
            Some(Vec::new())
        });
        assert_eq!(first, None);
        let second = resolve_stun_before(host, Instant::now() + STUN_TIMEOUT, || Some(Vec::new()));
        assert_eq!(second, None);
        assert!(start.elapsed() < STUN_TIMEOUT);
        release.send(()).unwrap();
        finished.recv_timeout(Duration::from_secs(3)).unwrap();
    }

    #[test]
    fn stun_deadline_bounds_udp_receive_and_prevents_late_sends() {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        let client = UdpSocket::bind("127.0.0.1:0").unwrap();
        let remote = server.local_addr().unwrap();
        let start = Instant::now();
        let result = probe_endpoint(&client, remote, start + Duration::from_millis(60));
        assert!(result.sent);
        assert_eq!(result.response, None);
        assert!(start.elapsed() < STUN_TIMEOUT);
        assert!(!probe_endpoint(&client, remote, start).sent);
        let skipped = run_family_probes_with(
            false, STUN_ENDPOINTS, start,
            |_, _| panic!("resolved after deadline"),
            |_, _, _| panic!("sent after deadline"),
        );
        assert!(skipped.queried_hosts.is_empty());
    }

    #[test]
    fn loopback_stun_server_roundtrips_over_udp_socket() {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        let server_addr = server.local_addr().unwrap();
        server.set_read_timeout(Some(Duration::from_secs(2))).unwrap();

        let handle = std::thread::spawn(move || {
            let mut buf = [0u8; 128];
            let (len, peer) = server.recv_from(&mut buf).unwrap();
            assert_eq!(len, 20);
            let mut tx = [0u8; 12];
            tx.copy_from_slice(&buf[8..20]);
            let resp = build_xor_mapped_v4_response(
                &tx,
                match peer.ip() {
                    IpAddr::V4(ip) => ip,
                    IpAddr::V6(_) => unreachable!(),
                },
                peer.port(),
            );
            server.send_to(&resp, peer).unwrap();
        });

        let client = UdpSocket::bind("127.0.0.1:0").unwrap();
        client.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let client_addr = client.local_addr().unwrap();
        let result = probe_endpoint(&client, server_addr, Instant::now() + STUN_CHECK_TIMEOUT);
        assert!(result.sent);
        let (mapped, _rtt) = result.response.expect("loopback STUN response");
        assert_eq!(mapped, client_addr);
        handle.join().unwrap();
    }
}
