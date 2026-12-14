//! The stand-in Home Assistant as a program: `fake_ha [--token T] [--ban-after N]`
//! listens on a free loopback port, prints `url=` and `token=` lines, and
//! serves until its input closes. The bench's Home Assistant, and what an
//! operator points `hass.url` at to try the `hass:` scheme without one.
#![allow(clippy::print_stdout, clippy::print_stderr, clippy::unwrap_used, clippy::expect_used)]

use oxrtc_hass::fake::{FakeConfig, FakeHa};

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let mut config = FakeConfig::default();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--token" => config.token = args.next().expect("--token needs a value"),
            "--ban-after" => config.ban_after = args.next().and_then(|n| n.parse().ok()),
            other => {
                eprintln!("unknown argument {other}; usage: fake_ha [--token T] [--ban-after N]");
                std::process::exit(2);
            }
        }
    }
    let ha = FakeHa::start(config).await.expect("bind a loopback port");
    println!("url={}", ha.url());
    println!("token={}", ha.token());
    // Serve until stdin closes (a launcher drops it to stop this).
    let mut line = String::new();
    while std::io::stdin().read_line(&mut line).is_ok_and(|n| n > 0) {
        line.clear();
    }
}
