//! A request to speak (`text`, `voice`, `lang`, F12C3): the checks and the
//! HTTP engine's URL and body expansion (never another host or path depth, the
//! body JSON holding the phrase and nothing else), and the private file a
//! phrase goes through, which an extension never takes out of its directory.
#![no_main]

use std::sync::OnceLock;

use libfuzzer_sys::fuzz_target;

fn dir() -> &'static oxrtc_ffmpeg::PrivateDir {
    static DIR: OnceLock<oxrtc_ffmpeg::PrivateDir> = OnceLock::new();
    DIR.get_or_init(|| oxrtc_ffmpeg::PrivateDir::new(&std::env::temp_dir()).expect("a directory"))
}

fuzz_target!(|data: &[u8]| {
    let mut parts = data.splitn(3, |b| *b == 0).map(String::from_utf8_lossy);
    let text = parts.next().unwrap_or_default();
    let voice = parts.next().unwrap_or_default();
    let lang = parts.next().unwrap_or_default();
    oxrtc_http_client::tts::fuzz_expand(&text, &voice, &lang);
    let file = dir().write(text.as_bytes(), &voice).expect("written");
    assert_eq!(file.path().parent(), Some(dir().path()));
});
