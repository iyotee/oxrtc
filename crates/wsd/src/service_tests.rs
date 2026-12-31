#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::net::{IpAddr, Ipv4Addr};
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

use super::*;
use crate::probe::{Probe, ProbeSpec};
use crate::random_message_id;
use crate::test_support::{LIVE, live_interface, skip};
use crate::test_support::{build_probe, parse_envelope};

fn device(listen: &str) -> DeviceEntry {
    DeviceEntry {
        endpoint: "urn:uuid:11111111-2222-4333-8444-555555555555".into(),
        types: Vec::new(),
        scopes: vec![
            "onvif://www.onvif.org/type/video_encoder".into(),
            "onvif://www.onvif.org/name/FixtureCam".into(),
            "onvif://www.onvif.org/hardware/oxrtc".into(),
        ],
        listen: listen.parse().unwrap(),
        port: 8080,
        path: "/onvif/device_service".into(),
        tls: false,
    }
}

fn config(interface: Ipv4Addr, hello: bool) -> ResponderConfig {
    ResponderConfig { interface: Interface::Addr(IpAddr::V4(interface)), hello, ..ResponderConfig::default() }
}

fn spec(interface: Ipv4Addr) -> ProbeSpec {
    ProbeSpec {
        interface: Interface::Addr(IpAddr::V4(interface)),
        window: Duration::from_secs(2),
        quiet_after: Duration::from_millis(900),
        ..ProbeSpec::default()
    }
}

/// Everything heard on the group for `window`, parsed.
async fn listen(listener: &mut DiscoveryListener, window: Duration) -> Vec<crate::test_support::Heard> {
    let mut heard = Vec::new();
    let _ = tokio::time::timeout(window, async {
        while let Ok(r) = listener.recv().await {
            heard.push(parse_envelope(&r.data));
        }
    })
    .await;
    heard
}

#[tokio::test]
async fn a_device_on_loopback_only_is_refused_with_the_reason() {
    let error = ResponderService::start(ResponderConfig::default(), vec![device("127.0.0.1")]).await.err().unwrap();
    assert!(matches!(error, ResponderError::NothingReachable));
    assert!(error.to_string().contains("listening beyond loopback"));
    let none = ResponderService::start(ResponderConfig::default(), Vec::new()).await.err().unwrap();
    assert!(matches!(none, ResponderError::NothingReachable));
}

#[tokio::test(flavor = "multi_thread")]
async fn our_own_probe_client_finds_the_responder_with_its_scopes_and_address() {
    let _live = LIVE.lock().await;
    let Some(interface) = live_interface() else { return skip("no interface to multicast on") };
    let service = ResponderService::start(config(interface, false), vec![device("0.0.0.0")]).await.unwrap();
    let devices = Probe::run(&spec(interface)).await.unwrap();
    let counters = service.counters();
    service.stop().await;

    assert_eq!(devices.len(), 1, "{devices:?}");
    let found = &devices[0];
    assert_eq!(found.device.endpoint, "urn:uuid:11111111-2222-4333-8444-555555555555");
    assert_eq!(found.device.xaddrs, [format!("http://{interface}:8080/onvif/device_service")]);
    assert!(found.device.scopes.contains(&"onvif://www.onvif.org/name/FixtureCam".to_owned()));
    assert!(counters.probes_answered.load(Relaxed) >= 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_probe_for_another_type_draws_no_answer() {
    let _live = LIVE.lock().await;
    let Some(interface) = live_interface() else { return skip("no interface to multicast on") };
    let service = ResponderService::start(config(interface, false), vec![device("0.0.0.0")]).await.unwrap();
    let mut asking = spec(interface);
    asking.types = vec![crate::QName::new(oxrtc_onvif::writer::ns::TDS, "Printer")];
    asking.window = Duration::from_millis(1200);
    asking.quiet_after = Duration::from_millis(400);
    let devices = Probe::run(&asking).await.unwrap();
    let counters = service.counters();
    service.stop().await;
    assert!(devices.is_empty(), "{devices:?}");
    assert_eq!(counters.probes_answered.load(Relaxed), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn hello_is_sent_at_the_start_repeated_and_bye_at_the_stop() {
    let _live = LIVE.lock().await;
    let Some(interface) = live_interface() else { return skip("no interface to multicast on") };
    let mut listener = DiscoveryListener::bind(Interface::Addr(IpAddr::V4(interface))).await.unwrap();
    let service = ResponderService::start(config(interface, true), vec![device("0.0.0.0")]).await.unwrap();
    let heard = listen(&mut listener, Duration::from_millis(2500)).await;
    let hellos = heard.iter().filter(|e| !e.bye && e.relates_to.is_none() && !e.matches.is_empty()).count();
    assert!((1..=3).contains(&hellos), "one Hello sent three times at most, heard {hellos}");
    let hello = heard.iter().find(|e| !e.bye && !e.matches.is_empty()).unwrap();
    assert_eq!(hello.matches[0].xaddrs, [format!("http://{interface}:8080/onvif/device_service")]);

    let (_, heard) = tokio::join!(service.stop(), listen(&mut listener, Duration::from_millis(1500)));
    assert!(heard.iter().any(|e| e.bye), "no Bye heard at the stop");
}

#[tokio::test(flavor = "multi_thread")]
async fn with_hello_off_nothing_is_ever_announced() {
    let _live = LIVE.lock().await;
    let Some(interface) = live_interface() else { return skip("no interface to multicast on") };
    let mut listener = DiscoveryListener::bind(Interface::Addr(IpAddr::V4(interface))).await.unwrap();
    let service = ResponderService::start(config(interface, false), vec![device("0.0.0.0")]).await.unwrap();
    let (heard, _) = tokio::join!(listen(&mut listener, Duration::from_millis(1500)), service.stop());
    assert!(heard.is_empty(), "announced although hello is off: {} messages", heard.len());
}

#[tokio::test(flavor = "multi_thread")]
async fn non_discoverable_silences_the_answers_and_a_changed_scope_is_announced() {
    let _live = LIVE.lock().await;
    let Some(interface) = live_interface() else { return skip("no interface to multicast on") };
    let mut listener = DiscoveryListener::bind(Interface::Addr(IpAddr::V4(interface))).await.unwrap();
    let service = ResponderService::start(config(interface, true), vec![device("0.0.0.0")]).await.unwrap();
    let _ = listen(&mut listener, Duration::from_millis(1200)).await;

    let mut changed = device("0.0.0.0");
    changed.scopes.push("onvif://www.onvif.org/location/porch".into());
    let (_, heard) =
        tokio::join!(service.set_devices(vec![changed]), listen(&mut listener, Duration::from_millis(1500)));
    let hello = heard.iter().find(|e| !e.bye && !e.matches.is_empty()).expect("no Hello for the changed scope");
    assert_eq!(hello.matches[0].metadata_version, 2);
    assert!(hello.matches[0].scopes.contains(&"onvif://www.onvif.org/location/porch".to_owned()));

    let (_, heard) = tokio::join!(service.set_discoverable(false), listen(&mut listener, Duration::from_millis(1200)));
    assert!(heard.iter().any(|e| e.bye), "NonDiscoverable sends Bye");
    let mut asking = spec(interface);
    asking.window = Duration::from_millis(1000);
    asking.quiet_after = Duration::from_millis(300);
    assert!(Probe::run(&asking).await.unwrap().is_empty());
    service.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_flood_of_probes_from_one_source_draws_two_answers() {
    let _live = LIVE.lock().await;
    let Some(interface) = live_interface() else { return skip("no interface to multicast on") };
    let service = ResponderService::start(config(interface, false), vec![device("0.0.0.0")]).await.unwrap();
    let prober = MulticastSender::bind_v4(interface, 1).unwrap();
    let group = SocketAddr::V4(SocketAddrV4::new(WSD_GROUP_V4, WSD_PORT));
    for _ in 0..30 {
        prober.send_to(&build_probe(&random_message_id(), &[], &[]), group).await.unwrap();
    }
    let mut answers = 0;
    let mut buf = vec![0u8; 8192];
    while let Ok(Ok((n, from))) = tokio::time::timeout(Duration::from_millis(1500), prober.recv(&mut buf)).await {
        assert!(n <= 4096);
        assert_eq!(from.ip(), IpAddr::V4(interface));
        answers += 1;
    }
    let counters = service.counters();
    service.stop().await;
    assert_eq!(answers, 2, "two answers a second to one source");
    assert!(counters.dropped_rate.load(Relaxed) >= 20, "{} dropped", counters.dropped_rate.load(Relaxed));
}
