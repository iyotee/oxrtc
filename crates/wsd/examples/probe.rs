//! A one-shot WS-Discovery probe, for the real-client proofs of `OVD1`/`OVD4`:
//! `cargo run -p oxrtc-wsd --example probe -- <interface address> [window ms]`.
//!
//! The interface address is mandatory on purpose: a proof names the interface
//! it probes on (this programme's LAN courtesy: the Hyper-V addresses of the
//! development PC, never the owner's LAN), it never defaults to "every
//! interface". Each device found is printed as one line of
//! `endpoint<TAB>xaddrs<TAB>scopes`, space-separated inside a field.
#![allow(clippy::print_stdout, clippy::print_stderr)]

use std::net::IpAddr;
use std::process::ExitCode;
use std::time::Duration;

use oxrtc_net::Interface;
use oxrtc_wsd::{Probe, ProbeSpec};

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let Some(addr) = args.next().and_then(|a| a.parse::<IpAddr>().ok()) else {
        eprintln!("usage: probe <interface address> [window ms]");
        return ExitCode::from(2);
    };
    let window = args.next().and_then(|a| a.parse::<u64>().ok()).unwrap_or(3000);
    let spec = ProbeSpec {
        interface: Interface::Addr(addr),
        window: Duration::from_millis(window),
        quiet_after: Duration::from_millis(600),
        ..ProbeSpec::default()
    };
    match Probe::run(&spec).await {
        Ok(devices) => {
            for d in &devices {
                let device = &d.device;
                let endpoint = Some(device.endpoint.as_str()).filter(|e| !e.is_empty()).unwrap_or("-");
                println!("{endpoint}\t{}\t{}", device.xaddrs.join(" "), device.scopes.join(" "));
            }
            eprintln!("{} device(s)", devices.len());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("probe failed: {e}");
            ExitCode::FAILURE
        }
    }
}
