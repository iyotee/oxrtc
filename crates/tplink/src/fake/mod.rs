//! A Tapo or Vigi camera in Rust, for the proofs of this crate and of the
//! scheme that will be built on it (tpl2): the `/stream` endpoint on a
//! loopback port, Digest, the `Key-Exchange` header, the client's JSON
//! request and parts of a canned MPEG-TS encrypted under the exchange's key.
//!
//! The fake is checked against a client written for real cameras, not
//! against this crate's own: `tests/go2rtc_oracle.rs` starts go2rtc 1.9.15
//! with `tapo://` / `vigi://` sources on it and reads what it serves with
//! FFmpeg. It is behind the `fake` feature (and compiled for this crate's
//! own tests): a build of the server never has it.

mod auth;
mod conn;

use std::net::SocketAddr;
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::net::TcpListener;
use tokio::task::{JoinHandle, JoinSet};

use crate::digest;

/// What the fake camera is, and how it misbehaves on request.
#[derive(Debug, Clone)]
pub struct FakeConfig {
    /// The account the Digest challenge accepts.
    pub digest_user: String,
    /// Its password, as the Digest hashes it (what a client derives).
    pub digest_password: String,
    /// The account the AES key and IV are derived from.
    pub key_user: String,
    /// Its password for the key.
    pub key_password: String,
    /// The camera's password is the SHA-256 of the cloud password
    /// (`encrypt_type="3"`), not the MD5.
    pub sha256: bool,
    /// A camera never provisioned: its `Key-Exchange` header says
    /// `username="none"` and the key comes from the vendor's default.
    pub unprovisioned: bool,
    /// The plain MPEG-TS the camera serves.
    pub media: Vec<u8>,
    /// Bytes of `media` in one part.
    pub part_size: usize,
    /// Wait between two parts.
    pub part_interval: Duration,
    /// Start `media` again when it ends, instead of going quiet.
    pub repeat: bool,
    /// Close the connection after this many parts.
    pub drop_after_parts: Option<usize>,
    /// The part (counted from 0 on a connection) whose padding byte is this.
    pub bad_pad: Option<(usize, u8)>,
}

impl FakeConfig {
    fn base(media: Vec<u8>) -> Self {
        Self {
            digest_user: "admin".into(),
            digest_password: String::new(),
            key_user: "admin".into(),
            key_password: String::new(),
            sha256: false,
            unprovisioned: false,
            media,
            part_size: 188 * 40,
            part_interval: Duration::from_millis(100),
            repeat: false,
            drop_after_parts: None,
            bad_pad: None,
        }
    }

    /// A Tapo camera whose cloud password is `cloud_password`: `admin` with
    /// the uppercase hex hash of it, for both the Digest and the key.
    #[must_use]
    pub fn tapo(cloud_password: &str, sha256: bool, media: Vec<u8>) -> Self {
        let hash = digest::tapo_cloud_password_hash(cloud_password, sha256);
        Self { digest_password: hash.clone(), key_password: hash, sha256, ..Self::base(media) }
    }

    /// A Vigi camera whose `admin` password is `password`: the Digest takes
    /// the encoded form, the key the plain one.
    #[must_use]
    pub fn vigi(password: &str, media: Vec<u8>) -> Self {
        Self {
            digest_password: digest::vigi_security_encode(password),
            key_password: password.to_owned(),
            ..Self::base(media)
        }
    }
}

/// What the camera has seen, for a test to read.
#[derive(Debug, Default)]
pub struct Stats {
    /// TCP connections accepted.
    pub connections: AtomicUsize,
    /// 401 challenges issued.
    pub challenges: AtomicUsize,
    /// Digest answers refused.
    pub rejected: AtomicUsize,
    /// Digest answers accepted.
    pub sessions: AtomicUsize,
    /// Media parts written.
    pub parts: AtomicUsize,
    /// The request targets of accepted sessions (`/stream`, `/stream?deviceId=..`).
    pub targets: Mutex<Vec<String>>,
    /// The JSON bodies clients sent.
    pub requests: Mutex<Vec<String>>,
}

pub(crate) struct Shared {
    pub(crate) config: FakeConfig,
    pub(crate) stats: Stats,
}

/// A running fake camera; dropping it stops it and every connection.
pub struct FakeCamera {
    addr: SocketAddr,
    shared: Arc<Shared>,
    task: JoinHandle<()>,
}

impl FakeCamera {
    /// Listens on a free loopback port.
    ///
    /// # Errors
    /// The listener could not be bound.
    pub async fn start(config: FakeConfig) -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let shared = Arc::new(Shared { config, stats: Stats::default() });
        let accepting = Arc::clone(&shared);
        let task = tokio::spawn(async move {
            // Dropping the set (the task aborted) ends every connection.
            let mut connections = JoinSet::new();
            while let Ok((stream, _)) = listener.accept().await {
                connections.spawn(conn::serve(stream, Arc::clone(&accepting)));
            }
        });
        Ok(Self { addr, shared, task })
    }

    /// The port it listens on.
    #[must_use]
    pub fn port(&self) -> u16 {
        self.addr.port()
    }

    /// What it has seen so far.
    #[must_use]
    pub fn stats(&self) -> &Stats {
        &self.shared.stats
    }
}

impl Drop for FakeCamera {
    fn drop(&mut self) {
        self.task.abort();
    }
}
