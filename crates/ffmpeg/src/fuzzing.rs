//! The harness of the audio player's input check, for the fuzz target
//! (`fuzz/`) and the property tests: any text a request may name as a sound
//! is classified without a panic, the same way twice, and what is accepted
//! reaches FFmpeg as one argument that is not an option, a protocol outside
//! the whitelist, or a path outside the policy's directories.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::play_args::{PlayLimits, play_args};
use crate::play_input::{InputPolicy, Pacing, PlayInput};

/// The media directory of the harness: made once, with a few files whose
/// names look like what they must not be taken for.
fn media_dir() -> Result<&'static Path, String> {
    static DIR: OnceLock<Result<PathBuf, String>> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("oxrtc-fuzz-play-{}", std::process::id()));
        let made = (|| -> std::io::Result<()> {
            std::fs::create_dir_all(dir.join("sub"))?;
            for name in ["a.wav", "-b.wav", "sp ace.wav", "sub/c.mp3", "100%.wav"] {
                std::fs::write(dir.join(name), b"RIFF")?;
            }
            Ok(())
        })();
        made.map(|()| crate::paths::plain(std::fs::canonicalize(&dir).unwrap_or(dir)))
            .map_err(|e| format!("the harness's directory: {e}"))
    })
    .as_ref()
    .map(PathBuf::as_path)
    .map_err(Clone::clone)
}

/// The words of FFmpeg's command line that start with a dash and are the
/// player's own.
const OPTIONS: [&str; 24] = [
    "-hide_banner",
    "-nostdin",
    "-nostats",
    "-v",
    "-re",
    "-fflags",
    "-flags",
    "-probesize",
    "-analyzeduration",
    "-stream_loop",
    "-rtsp_transport",
    "-protocol_whitelist",
    "-format_whitelist",
    "-i",
    "-vn",
    "-sn",
    "-dn",
    "-map",
    "-af",
    "-ac",
    "-ar",
    "-t",
    "-f",
    "-flush_packets",
];

/// The host of a URL as FFmpeg's `av_url_split` reads it: the authority ends at
/// the first `/` or `?`, the user information at the last `@`.
fn host_as_ffmpeg_reads_it(url: &str) -> Option<&str> {
    let rest = url.split_once("://")?.1;
    let authority = rest.split(['/', '?']).next()?;
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    if let Some(inner) = host_port.strip_prefix('[') {
        return inner.split_once(']').map(|(h, _)| h);
    }
    Some(host_port.rsplit_once(':').map_or(host_port, |(h, _)| h))
}

/// Why an accepted input is not safe to hand to FFmpeg, if it is not.
fn check_accepted(input: &PlayInput, flags: u8, dir: &Path) -> Result<(), String> {
    let (allow_urls, allow_private, any_path) = (flags & 1 != 0, flags & 2 != 0, flags & 4 != 0);
    let argument = input.argument();
    if argument.is_empty() || argument.starts_with('-') || argument.chars().any(char::is_control) {
        return Err(format!("an argument that is empty, an option or holds a control character: {argument:?}"));
    }
    if input.is_file() {
        let path = input.path().ok_or("a file with no path")?;
        if path.to_str() != Some(argument) || !path.is_absolute() || !input.realtime() {
            return Err(format!("a file that is not its absolute path, read at its rate: {argument:?}"));
        }
        if !path.is_file() {
            return Err(format!("a file that is not one: {argument:?}"));
        }
        if !any_path && !path.starts_with(dir) {
            return Err(format!("a path outside the media directory: {argument:?}"));
        }
        return Ok(());
    }
    if !allow_urls || input.path().is_some() {
        return Err(format!("a URL while the policy refuses them: {argument:?}"));
    }
    let scheme_ok = ["http://", "https://", "rtsp://", "rtsps://"].iter().any(|s| argument.starts_with(s));
    if !scheme_ok || argument.chars().any(|c| c.is_whitespace() || matches!(c, '\\' | '"' | '<' | '>')) {
        return Err(format!("a URL of another scheme, or with a space or a quote: {argument:?}"));
    }
    if !allow_private {
        let host = host_as_ffmpeg_reads_it(argument).ok_or("a URL with no host")?;
        let name = host.trim_end_matches('.').to_ascii_lowercase();
        let private = match name.parse::<IpAddr>() {
            Ok(IpAddr::V4(ip)) => is_private_v4(ip),
            Ok(IpAddr::V6(ip)) => is_private_v6(ip),
            Err(_) => !name.contains('.') || name == "localhost" || name.ends_with(".localhost"),
        };
        if private {
            return Err(format!("a private host {host:?} let in by a policy that refuses them: {argument:?}"));
        }
    }
    Ok(())
}

fn is_private_v4(ip: Ipv4Addr) -> bool {
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_multicast()
}

fn is_private_v6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_private_v4(v4);
    }
    let first = ip.segments().first().copied().unwrap_or(0);
    ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || (first & 0xfe00) == 0xfc00
        || (first & 0xffc0) == 0xfe80
}

/// The command line made for an accepted input: one `-i` and the input after it,
/// and no other word that is not the player's own.
fn check_args(input: &PlayInput) -> Result<(), String> {
    let args = play_args(input, &PlayLimits::default());
    let at = args.iter().position(|a| a == "-i").ok_or("no -i")?;
    if args.iter().filter(|a| a.as_str() == "-i").count() != 1
        || args.get(at + 1).map(String::as_str) != Some(input.argument())
    {
        return Err("the input is not the one argument after the one -i".into());
    }
    let list =
        args.get(args.iter().position(|a| a == "-protocol_whitelist").ok_or("no whitelist")? + 1).ok_or("no list")?;
    let allowed = if input.is_file() { "file" } else { "http,https,tcp,tls,crypto,rtp,udp,rtsp" };
    if list != allowed {
        return Err(format!("the whitelist is {list:?}, not {allowed:?}"));
    }
    // A local file is read with the demuxers of single files, a URL (it may be a playlist) with all.
    let demuxers =
        args.iter().position(|a| a == "-format_whitelist").and_then(|at| args.get(at + 1)).map(String::as_str);
    let wanted = input.is_file().then_some(crate::protocols::FILE_DEMUXERS);
    if demuxers != wanted {
        return Err(format!("the demuxer list is {demuxers:?}, not {wanted:?}"));
    }
    for (i, word) in args.iter().enumerate() {
        if i != at + 1 && word.starts_with('-') && !OPTIONS.contains(&word.as_str()) && word.parse::<f64>().is_err() {
            return Err(format!("a word that is not the player's own: {word:?}"));
        }
        if word.is_empty() {
            return Err("an empty argument".into());
        }
    }
    Ok(())
}

/// Classifies the text of `data` (its first byte the policy and the pacing, the rest
/// a text, bytes that are not UTF-8 replaced) and checks what it gives.
///
/// # Errors
///
/// The invariant that broke.
pub fn play_input(data: &[u8]) -> Result<(), String> {
    let Some((flags, rest)) = data.split_first() else { return Ok(()) };
    let dir = media_dir()?;
    let policy = InputPolicy {
        media_dirs: vec![dir.to_owned()],
        allow_urls: flags & 1 != 0,
        allow_private_urls: flags & 2 != 0,
        any_path: flags & 4 != 0,
    };
    let pacing = match (flags >> 3) & 3 {
        0 => Pacing::Auto,
        1 => Pacing::Realtime,
        _ => Pacing::Live,
    };
    let text = String::from_utf8_lossy(rest);
    let first = PlayInput::classify(&text, pacing, &policy);
    if first != PlayInput::classify(&text, pacing, &policy) {
        return Err("two answers for the same text".into());
    }
    match first {
        Err(error) => {
            let said = error.to_string();
            if said.is_empty() || said.chars().any(char::is_control) {
                return Err(format!("an error text that is empty or holds a control character: {said:?}"));
            }
            Ok(())
        }
        Ok(input) => {
            check_accepted(&input, *flags, dir)?;
            check_args(&input)?;
            let shown = format!("{input} {input:?}");
            if shown.chars().any(char::is_control) {
                return Err(format!("a display with a control character: {shown:?}"));
            }
            Ok(())
        }
    }
}

/// The two readers of FFmpeg's text a hardware probe has: `ffmpeg -encoders`
/// and the error output of a failed run (its first byte says whether a line
/// with a credential is put in front of it).
///
/// # Errors
///
/// The invariant that broke.
pub fn encoder_listing(data: &[u8]) -> Result<(), String> {
    crate::hardware::fuzz::listing_bytes(data)
}

/// The readers of what `ffmpeg -version`, `-decoders`, `-filters`, `-hwaccels`,
/// `-devices` and `-protocols` print, and the flags the answer decides (its
/// first byte says which listing the rest is given as): never a panic, the same
/// answer twice, every name a short word of the text, the sets bounded, a
/// listing the sum of its lines, the burst flag added once and only before a `-re`.
///
/// # Errors
///
/// The invariant that broke.
pub fn caps_listing(data: &[u8]) -> Result<(), String> {
    crate::caps::fuzz::listing_bytes(data)
}

/// The reader of a source's `#drawtext=` value (its first byte the flags, bit 0
/// allowing fontconfig): read or refused without a panic, the same way twice; what
/// is accepted is a filter with no free `,` `;` `[` `]`, only options of the table,
/// a font of the list, and which reads back as itself.
///
/// # Errors
///
/// The invariant that broke.
pub fn drawtext_value(data: &[u8]) -> Result<(), String> {
    crate::filters::drawtext::fuzz::drawtext_bytes(data)
}

/// The checker of inline `#raw=` and `#input=` arguments (its first byte the
/// flags: bit 0 reads an input template, bit 1 gives it a font): read or
/// refused without a panic, the same way twice; what is accepted is options
/// of the table with values of their kinds, no path, no second input, and it
/// reads back as itself.
///
/// # Errors
///
/// The invariant that broke.
pub fn rawargs_text(data: &[u8]) -> Result<(), String> {
    crate::rawargs::fuzz::rawargs_bytes(data)
}

/// The reader of the YUV4MPEG2 file `stream.y4m` passes on (its first byte the
/// size of the first piece of the walk): any bytes are a header, an incomplete
/// one or an error without a panic, the same way twice; a header is small and
/// its numbers bounded, and the frames after it are walked to the same end
/// whatever the way the bytes are cut.
///
/// # Errors
///
/// The invariant that broke.
pub fn y4m_header(data: &[u8]) -> Result<(), String> {
    crate::y4m_fuzz::y4m_bytes(data)
}

/// The check of the file an `ffmpeg:` source reads (its first byte the flags:
/// bit 0 reads the text by Windows' rules): refused, or a regular file under
/// the root handed over as `file:` and its canonical path, never an option, no
/// `..` left, the same answer twice, and resolved to itself a second time.
///
/// # Errors
///
/// The invariant that broke.
pub fn paths_text(data: &[u8]) -> Result<(), String> {
    crate::paths_fuzz::paths_bytes(data)
}

#[cfg(test)]
#[path = "fuzzing_tests.rs"]
mod tests;
