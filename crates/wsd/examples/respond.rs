//! A WS-Discovery responder with one fixture device, for the real-client
//! proofs of `OVD2`/`OVD4`:
//! `cargo run -p oxrtc-wsd --example respond -- <interface address | all> [seconds] [hello] [port]`.
//!
//! The interface address is mandatory on purpose: a proof names the interface
//! it answers on (this programme's LAN courtesy: a Hyper-V address of the
//! development PC, or the LAN interface passively, with `hello` left off so
//! that nothing is ever announced), it never defaults to "every interface"
//! (`all` asks for it by name: a passive listen to find which interface a
//! third-party client's probe leaves by).
//! The fixture device is named `oxrtc-fixture`, listens on every address at
//! the given port (default 18080: nothing listens there, a discovery proof
//! needs only the address), and is listed as one line on start. `hello`
//! turns the `Hello` and `Bye` announcements on.
#![allow(clippy::print_stdout, clippy::print_stderr)]

use std::net::IpAddr;
use std::process::ExitCode;
use std::time::Duration;

use oxrtc_net::Interface;
use oxrtc_wsd::device::DeviceEntry;
use oxrtc_wsd::{ResponderConfig, ResponderService};

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let first = args.next().unwrap_or_default();
    let interface = match first.parse::<IpAddr>() {
        Ok(addr) => Interface::Addr(addr),
        Err(_) if first == "all" => Interface::All,
        Err(_) => {
            eprintln!("usage: respond <interface address | all> [seconds] [hello] [port]");
            return ExitCode::from(2);
        }
    };
    let seconds = args.next().and_then(|a| a.parse::<u64>().ok()).unwrap_or(20);
    let hello = args.next().is_some_and(|a| a == "hello");
    let port = args.next().and_then(|a| a.parse::<u16>().ok()).unwrap_or(18080);
    let device = DeviceEntry {
        endpoint: "urn:uuid:6f1c2a52-0d3b-4c8e-9a41-0123456789ab".into(),
        types: Vec::new(),
        scopes: vec![
            "onvif://www.onvif.org/type/video_encoder".into(),
            "onvif://www.onvif.org/type/Network_Video_Transmitter".into(),
            "onvif://www.onvif.org/Profile/Streaming".into(),
            "onvif://www.onvif.org/Profile/T".into(),
            "onvif://www.onvif.org/name/oxrtc-fixture".into(),
            "onvif://www.onvif.org/hardware/oxrtc".into(),
            "onvif://www.onvif.org/location/bench".into(),
        ],
        listen: std::net::Ipv4Addr::UNSPECIFIED.into(),
        port,
        path: "/onvif/device_service".into(),
        tls: false,
    };
    let config = ResponderConfig { interface, hello, ..ResponderConfig::default() };
    match ResponderService::start(config, vec![device]).await {
        Ok(service) => {
            eprintln!("responding on {first} for {seconds} s (hello {hello}), joined {:?}", service.joined());
            tokio::time::sleep(Duration::from_secs(seconds)).await;
            let counters = service.counters();
            service.stop().await;
            eprintln!(
                "answered {} probes, dropped {}",
                counters.probes_answered.load(std::sync::atomic::Ordering::Relaxed),
                counters.dropped()
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("respond failed: {e}");
            ExitCode::FAILURE
        }
    }
}
