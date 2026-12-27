//! An HLS origin for the tests that read one through FFmpeg (HSPR2): FFmpeg
//! itself packages a live window (the real packager, MPEG-TS or fMP4 segments,
//! one key or none) into a folder, and a small HTTP/1.1 server serves that
//! folder with keep-alive, counting connections and requests. A playlist can
//! be replaced by one the test writes (a hostile one names what it should not).
#![allow(dead_code, missing_docs)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::process::{Child, Command};

use super::Tools;

/// What the origin was asked for, shared with the serving tasks.
#[derive(Default)]
pub struct Seen {
    pub connections: AtomicUsize,
    /// The path of every request, in order.
    pub paths: Mutex<Vec<String>>,
    /// Files that stand in for the folder's: path (with its slash) -> body.
    pub overrides: Mutex<BTreeMap<String, Vec<u8>>>,
}

impl Seen {
    /// How many requests named a path that ends with `suffix`.
    pub fn count(&self, suffix: &str) -> usize {
        self.paths.lock().unwrap().iter().filter(|p| p.ends_with(suffix)).count()
    }
}

/// The folder FFmpeg writes and the server that shows it.
pub struct HlsOrigin {
    pub port: u16,
    pub dir: PathBuf,
    pub seen: Arc<Seen>,
    task: tokio::task::JoinHandle<()>,
    packager: Option<Child>,
}

/// How the packager cuts the stream.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Packaging {
    /// MPEG-TS segments.
    Ts,
    /// CMAF (fragmented MP4) segments with an init segment.
    Fmp4,
    /// MPEG-TS segments, AES-128 with a key served at `/key.bin`.
    TsAes128,
}

impl Drop for HlsOrigin {
    fn drop(&mut self) {
        self.task.abort();
        if let Some(packager) = self.packager.as_mut() {
            let _ = packager.start_kill();
        }
    }
}

impl HlsOrigin {
    /// The server, over `dir`, on a port of its own.
    pub async fn serve(dir: &Path) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Seen::default());
        let (root, shown) = (dir.to_owned(), seen.clone());
        let task = tokio::spawn(async move {
            loop {
                let Ok((socket, _)) = listener.accept().await else { return };
                shown.connections.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(answer(socket, root.clone(), shown.clone()));
            }
        });
        Self { port, dir: dir.to_owned(), seen, task, packager: None }
    }

    /// The URL of `path` on this origin.
    pub fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}/{path}", self.port)
    }

    /// Starts FFmpeg packaging a live 640x360 H.264 and AAC test signal with
    /// 1 s segments (a window of 6) into the folder, `seconds` long (the
    /// playlist then ends: `#EXT-X-ENDLIST`), and waits for `index.m3u8` to
    /// list two segments.
    pub async fn package(&mut self, tools: &Tools, how: Packaging, seconds: u32) {
        let mut args: Vec<String> = ["-hide_banner", "-v", "error", "-re", "-f", "lavfi", "-i"]
            .map(String::from)
            .into_iter()
            .chain(["testsrc2=size=640x360:rate=25".to_owned(), "-f".into(), "lavfi".into(), "-i".into()])
            .chain(["sine=frequency=440:sample_rate=48000".to_owned()])
            .chain(["-t".to_owned(), seconds.to_string()])
            .chain("-c:v libx264 -preset ultrafast -tune zerolatency -g 25 -keyint_min 25 -sc_threshold 0 -pix_fmt yuv420p".split(' ').map(String::from))
            .chain("-c:a aac -b:a 64k -ac 1 -f hls -hls_time 1 -hls_list_size 6 -hls_flags delete_segments+independent_segments".split(' ').map(String::from))
            .collect();
        match how {
            Packaging::Ts => {}
            Packaging::Fmp4 => args.extend(["-hls_segment_type".to_owned(), "fmp4".into()]),
            Packaging::TsAes128 => {
                // The key, and a file that tells FFmpeg its address, its path and the IV every segment is
                // given (FFmpeg's own IV is the segment's number, which a reader works out: no `IV=` line).
                std::fs::write(self.dir.join("key.bin"), *b"0123456789abcdef").unwrap();
                let info = self.dir.join("key.info");
                let text = format!("{}\n{}\n", self.url("key.bin"), self.dir.join("key.bin").display());
                std::fs::write(&info, text).unwrap();
                args.extend(["-hls_key_info_file".to_owned(), info.display().to_string()]);
            }
        }
        args.extend(["-hls_segment_filename".to_owned(), "seg%d.ts".into(), "index.m3u8".into()]);
        if how == Packaging::Fmp4 {
            let at = args.iter().position(|a| a == "seg%d.ts").unwrap();
            args[at] = "seg%d.m4s".into();
        }
        let log = std::fs::File::create(self.dir.join("packager.log")).unwrap();
        let child = Command::new(&tools.ffmpeg)
            .args(&args)
            .current_dir(&self.dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(log)
            .kill_on_drop(true)
            .spawn()
            .unwrap_or_else(|e| panic!("{} exists but did not start: {e}", tools.ffmpeg.display()));
        self.packager = Some(child);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            let text = std::fs::read_to_string(self.dir.join("index.m3u8")).unwrap_or_default();
            if text.matches("#EXTINF").count() >= 2 {
                return;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the packager wrote no playlist in 20 s: {}",
                std::fs::read_to_string(self.dir.join("packager.log")).unwrap_or_default()
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Replaces `path` with `body` for every reader.
    pub fn replace(&self, path: &str, body: &str) {
        self.seen.overrides.lock().unwrap().insert(format!("/{path}"), body.as_bytes().to_vec());
    }
}

/// One connection: requests until the client leaves.
async fn answer(mut socket: tokio::net::TcpStream, root: PathBuf, seen: Arc<Seen>) {
    let mut buf = Vec::new();
    loop {
        while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
            let mut chunk = [0u8; 2048];
            match socket.read(&mut chunk).await {
                Ok(0) | Err(_) => return,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
            }
        }
        let end = buf.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
        let head = String::from_utf8_lossy(&buf[..end]).into_owned();
        buf.drain(..end);
        let target = head.lines().next().unwrap_or_default().split(' ').nth(1).unwrap_or("/").to_owned();
        let path = target.split('?').next().unwrap_or("/").to_owned();
        seen.paths.lock().unwrap().push(path.clone());
        let body = {
            let replaced = seen.overrides.lock().unwrap().get(&path).cloned();
            replaced.or_else(|| {
                let name = path.trim_start_matches('/');
                (!name.is_empty() && !name.contains("..") && !name.contains('/'))
                    .then(|| std::fs::read(root.join(name)).ok())
                    .flatten()
            })
        };
        let kind = match path.rsplit('.').next() {
            Some("m3u8") => "application/vnd.apple.mpegurl",
            Some("ts") => "video/mp2t",
            Some("m4s" | "mp4") => "video/mp4",
            _ => "application/octet-stream",
        };
        let reply = match body {
            Some(body) => {
                let mut out = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-cache\r\n\r\n",
                    body.len()
                )
                .into_bytes();
                out.extend_from_slice(&body);
                out
            }
            None => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_vec(),
        };
        if socket.write_all(&reply).await.is_err() {
            return;
        }
    }
}
