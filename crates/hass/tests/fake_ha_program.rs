//! The stand-in Home Assistant as the program the bench and the add-on harness
//! start (`examples/fake_ha.rs`): it serves WHILE its input is held open, which
//! is how its launcher keeps it alive and later stops it.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn the_program_answers_while_its_input_is_open() {
    // `cargo test` builds the examples beside the test binaries.
    let tests = std::env::current_exe().expect("this test's own path");
    let program = tests
        .parent()
        .and_then(std::path::Path::parent)
        .expect("target/<profile>/deps")
        .join("examples")
        .join(format!("fake_ha{}", std::env::consts::EXE_SUFFIX));
    assert!(program.exists(), "{} is not built: cargo build -p oxrtc-hass --example fake_ha", program.display());
    let mut running = Running(
        Command::new(program)
            .args(["--token", "t", "--ws-path", "/core/websocket"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("start fake_ha"),
    );
    let mut first = String::new();
    // Held to the end: the program prints a second line, and a closed pipe would end it there.
    let mut output = BufReader::new(running.0.stdout.take().unwrap());
    output.read_line(&mut first).unwrap();
    let address = first.trim().strip_prefix("url=http://").expect("the url line").to_owned();

    let mut socket = TcpStream::connect(address).unwrap();
    socket.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    socket
        .write_all(
            b"GET /core/websocket HTTP/1.1\r\nHost: x\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
              Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n",
        )
        .unwrap();
    let mut seen = Vec::new();
    let mut chunk = [0_u8; 1024];
    while !String::from_utf8_lossy(&seen).contains("auth_required") {
        let read = socket.read(&mut chunk).expect("fake_ha answered nothing while its input was open");
        assert!(read > 0, "fake_ha closed the connection");
        seen.extend_from_slice(&chunk[..read]);
    }
}
