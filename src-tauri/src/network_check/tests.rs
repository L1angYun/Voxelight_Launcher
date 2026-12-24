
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
