//! The stand-in Home Assistant as a program:
//! `fake_ha [--token T] [--ban-after N] [--tls CA_PEM_OUT] [--ws-path PATH]
//! [--provider URL --stream NAME [--provider-authorization VALUE]] [--data-channel LABEL]`
//! listens on a free loopback port, prints `url=` and `token=` lines, and
//! serves until its input closes. The bench's Home Assistant, and what an
//! operator points `hass.url` at to try the `hass:` scheme without one.
#![allow(clippy::print_stdout, clippy::print_stderr, clippy::unwrap_used, clippy::expect_used)]

use oxrtc_hass::fake::{FakeAnswer, FakeConfig, FakeHa, self_signed};

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let mut config = FakeConfig::default();
    let (mut provider, mut stream, mut authorization) = (None, None, None);
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--token" => config.token = args.next().expect("--token needs a value"),
            "--ban-after" => config.ban_after = args.next().and_then(|n| n.parse().ok()),
            // Serves TLS with a fresh self-signed certificate for 127.0.0.1 and localhost,
            // and writes its PEM to the path given (what `hass.ca_file` is pointed at).
            "--tls" => {
                let (tls, pem) = self_signed(&["127.0.0.1", "localhost"]);
                std::fs::write(args.next().expect("--tls needs a path"), pem).expect("write the certificate");
                config.tls = Some(tls);
            }
            // The WebRTC cameras are answered by this server's `POST /api/webrtc?src=NAME` (what
            // Home Assistant's go2rtc integration does), so a real peer can be proven against it.
            "--provider" => provider = args.next(),
            "--stream" => stream = args.next(),
            "--provider-authorization" => authorization = args.next(),
            "--data-channel" => config.webrtc.data_channel = args.next(),
            // `/core/websocket` is the Supervisor's proxy.
            "--ws-path" => config.ws_path = args.next().expect("--ws-path needs a value"),
            other => {
                eprintln!(
                    "unknown argument {other}; usage: fake_ha [--token T] [--ban-after N] [--tls CA_PEM_OUT] [--ws-path PATH] [--provider URL --stream NAME] [--data-channel LABEL]"
                );
                std::process::exit(2);
            }
        }
    }
    if let (Some(url), Some(stream)) = (provider, stream) {
        config.webrtc.answer = FakeAnswer::Provider { url, stream, authorization };
    }
    let ha = FakeHa::start(config).await.expect("bind a loopback port");
    println!("url={}", ha.url());
    println!("token={}", ha.token());
    // Serve until stdin closes (a launcher drops it to stop this). Read off the
    // runtime's one thread: a blocking read there would stop the serving.
    let closed = tokio::task::spawn_blocking(|| {
        let mut line = String::new();
        while std::io::stdin().read_line(&mut line).is_ok_and(|n| n > 0) {
            line.clear();
        }
    });
    let _ = closed.await;
}
