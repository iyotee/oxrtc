//! What a user's `pass:` can be, read from text (F20A2).
//!
//! | Written | Meaning |
//! |---|---|
//! | `hunter2` | the password itself, any characters but control ones, at most 1024 bytes |
//! | `plain:sha256:x` | the password `sha256:x`: `plain:` says "literal" for a password that starts like one of the lines below |
//! | `sha256:<base64>` | MediaMTX's line: the base64 of the unsalted SHA-256 (accepted, warned about once at start) |
//! | `argon2:<PHC>` or a bare `$argon2id$...` / `$argon2i$...` | Argon2 (argon2d is refused) |
//! | `bcrypt:$2y$...` or a bare `$2a$`, `$2b$`, `$2y$` | bcrypt |
//! | `ha1:<32 hex>`, `ha1-sha256:<64 hex>` | the Digest key of `user:oxrtc:password`: Digest works without the password being kept |
//! | `file:<path>` | the line above read from a file once (Docker and Kubernetes secrets), a trailing newline trimmed, at most 1 KiB |
//!
//! A hashed line asking for more than [`Options`] allow (Argon2 memory, passes
//! and lanes, bcrypt cost) is refused when it is read, so that a file cannot
//! make every login cost seconds or gigabytes. No error quotes the text it read
//! or the path of a file, and `Debug` shows the kind only.

use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};

use argon2::password_hash::PasswordHash;
use base64::Engine as _;
use base64::alphabet::STANDARD;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};

use crate::hashing::{Ha1Algorithm, hex_decode};

/// The longest secret line, a password included: 1024 bytes.
pub const MAX_SECRET_BYTES: usize = 1024;
/// The longest file a `file:` secret is read from: 1 KiB.
pub const MAX_FILE_BYTES: u64 = 1024;

/// SHA-256's output, the length of a `sha256:` line's decoded part.
const SHA256_LEN: usize = 32;
/// A bcrypt line: `$2y$` + two digits + `$` + 22 salt and 31 hash characters.
const BCRYPT_LEN: usize = 60;
/// The shortest salt Argon2 takes, in bytes.
const ARGON2_MIN_SALT: usize = 8;

/// Base64 as MediaMTX writes it (standard alphabet) with the padding optional.
const BASE64: GeneralPurpose = GeneralPurpose::new(
    &STANDARD,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

/// How far a hashed line may ask the verifier to go, and where a relative
/// `file:` path starts. The defaults are `auth.argon2_max_memory_kib` (64 MiB),
/// ten passes, eight lanes and bcrypt cost 14.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    /// Argon2 memory, KiB.
    pub argon2_max_memory_kib: u32,
    /// Argon2 passes (`t`).
    pub argon2_max_passes: u32,
    /// Argon2 lanes (`p`).
    pub argon2_max_lanes: u32,
    /// bcrypt cost (log2 of the rounds).
    pub bcrypt_max_cost: u32,
    /// What a relative `file:` path is relative to (the process's directory when `None`).
    pub base_dir: Option<PathBuf>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            argon2_max_memory_kib: 64 * 1024,
            argon2_max_passes: 10,
            argon2_max_lanes: 8,
            bcrypt_max_cost: 14,
            base_dir: None,
        }
    }
}

/// Why a secret line was refused. Never quotes the line or a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SecretError {
    /// The line (or the file's content) is empty.
    #[error("the credential is empty")]
    Empty,
    /// More than [`MAX_SECRET_BYTES`] bytes.
    #[error("the credential is longer than {MAX_SECRET_BYTES} bytes")]
    TooLong,
    /// A control character (newline, tab, NUL, DEL...).
    #[error("the credential has a control character")]
    Control,
    /// `sha256:` not followed by the base64 of 32 bytes.
    #[error("sha256: wants the base64 of a 32-byte SHA-256")]
    BadSha256,
    /// `argon2:` or `$argon2...` that is not a PHC string oxrtc can verify.
    #[error("the Argon2 line is not a valid PHC string (argon2id or argon2i, salt of 8 bytes or more)")]
    BadArgon2,
    /// Argon2d: the variant whose memory access leaks through timing.
    #[error("argon2d is refused: use argon2id")]
    Argon2d,
    /// `bcrypt:` or `$2a$`, `$2b$`, `$2y$` that is not a 60-character bcrypt hash.
    #[error("the bcrypt line is not a valid $2a$, $2b$ or $2y$ hash")]
    BadBcrypt,
    /// `ha1:` not followed by 32 hex digits, `ha1-sha256:` by 64.
    #[error("ha1: wants 32 hex digits, ha1-sha256: 64")]
    BadHa1,
    /// Argon2 memory above `argon2_max_memory_kib`.
    #[error("the Argon2 memory is above the limit (argon2_max_memory_kib)")]
    Argon2Memory,
    /// Argon2 passes above the limit.
    #[error("the Argon2 passes are above the limit")]
    Argon2Passes,
    /// Argon2 lanes above the limit.
    #[error("the Argon2 lanes are above the limit")]
    Argon2Lanes,
    /// bcrypt cost above the limit.
    #[error("the bcrypt cost is above the limit")]
    BcryptCost,
    /// `file:` with no path.
    #[error("file: wants a path")]
    NoPath,
    /// The file named by `file:` could not be read (missing, a directory, no right).
    #[error("the credential file cannot be read")]
    FileUnreadable,
    /// The file is longer than [`MAX_FILE_BYTES`] or is not UTF-8 text.
    #[error("the credential file is longer than {MAX_FILE_BYTES} bytes or is not UTF-8")]
    FileInvalid,
    /// A `file:` secret whose content is itself a `file:` (or the text reader met `file:`).
    #[error("file: cannot be nested, and is read by Secret::parse only")]
    FileNested,
}

/// The kinds of secret, for counts and the start-up summary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SecretKind {
    /// A password kept as it is.
    Plain,
    /// MediaMTX's unsalted SHA-256.
    Sha256,
    /// Argon2id or Argon2i.
    Argon2,
    /// bcrypt.
    Bcrypt,
    /// A Digest key over MD5.
    Ha1,
    /// A Digest key over SHA-256.
    Ha1Sha256,
}

impl SecretKind {
    /// The name the summary and the counters use.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Plain => "plain",
            Self::Sha256 => "sha256",
            Self::Argon2 => "argon2",
            Self::Bcrypt => "bcrypt",
            Self::Ha1 => "ha1",
            Self::Ha1Sha256 => "ha1-sha256",
        }
    }
}

/// Argon2's work factor, as read from a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Argon2Cost {
    /// Memory, KiB.
    pub memory_kib: u32,
    /// Passes.
    pub passes: u32,
    /// Lanes.
    pub lanes: u32,
}

/// What a user's password is kept as. `Debug` shows the kind and a hash's work
/// factor, never the bytes.
#[derive(Clone)]
pub enum Secret {
    /// The password.
    Plain(Box<[u8]>),
    /// SHA-256 of the password.
    Sha256([u8; SHA256_LEN]),
    /// A PHC string, checked when read.
    Argon2 {
        /// `$argon2id$v=19$m=..,t=..,p=..$salt$hash`.
        phc: Box<str>,
        /// What it asks of the verifier.
        cost: Argon2Cost,
    },
    /// A `$2y$..` hash (the line's `$2a$` and `$2b$` kept as written).
    Bcrypt {
        /// The 60-character hash.
        hash: Box<str>,
        /// Its cost.
        cost: u32,
    },
    /// The Digest key MD5 or SHA-256 of `user:oxrtc:password`.
    Ha1 {
        /// Which hash.
        algorithm: Ha1Algorithm,
        /// 16 or 32 bytes.
        key: Box<[u8]>,
    },
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Argon2 { cost, .. } => {
                write!(f, "Secret(argon2 m={} t={} p={})", cost.memory_kib, cost.passes, cost.lanes)
            }
            Self::Bcrypt { cost, .. } => write!(f, "Secret(bcrypt cost={cost})"),
            other => write!(f, "Secret({})", other.kind().as_str()),
        }
    }
}

impl Secret {
    /// Reads a `pass:` line, `file:<path>` included. See the module's table.
    pub fn parse(line: &str, options: &Options) -> Result<Self, SecretError> {
        match line.strip_prefix("file:") {
            Some(path) => Self::from_file(path, options),
            None => Self::parse_text(line, options),
        }
    }

    /// Reads a line that is not a `file:` one: no file is opened (what the
    /// fuzz harness and a text already in memory call).
    pub fn parse_text(line: &str, options: &Options) -> Result<Self, SecretError> {
        if line.is_empty() {
            return Err(SecretError::Empty);
        }
        if line.len() > MAX_SECRET_BYTES {
            return Err(SecretError::TooLong);
        }
        if line.chars().any(char::is_control) {
            return Err(SecretError::Control);
        }
        if line.starts_with("file:") {
            return Err(SecretError::FileNested);
        }
        if let Some(rest) = line.strip_prefix("plain:") {
            return Self::plain(rest);
        }
        if let Some(rest) = line.strip_prefix("sha256:") {
            let bytes = BASE64.decode(rest).map_err(|_| SecretError::BadSha256)?;
            return Ok(Self::Sha256(bytes.try_into().map_err(|_| SecretError::BadSha256)?));
        }
        if let Some(rest) = line.strip_prefix("argon2:") {
            return Self::argon2(rest, options);
        }
        if let Some(rest) = line.strip_prefix("bcrypt:") {
            return Self::bcrypt(rest, options);
        }
        if let Some(rest) = line.strip_prefix("ha1-sha256:") {
            return Self::ha1(rest, Ha1Algorithm::Sha256);
        }
        if let Some(rest) = line.strip_prefix("ha1:") {
            return Self::ha1(rest, Ha1Algorithm::Md5);
        }
        if line.starts_with("$argon2") {
            return Self::argon2(line, options);
        }
        if is_bcrypt_prefix(line) {
            return Self::bcrypt(line, options);
        }
        Self::plain(line)
    }

    fn plain(text: &str) -> Result<Self, SecretError> {
        if text.is_empty() {
            return Err(SecretError::Empty);
        }
        Ok(Self::Plain(text.as_bytes().into()))
    }

    fn argon2(phc: &str, options: &Options) -> Result<Self, SecretError> {
        let hash = PasswordHash::new(phc).map_err(|_| SecretError::BadArgon2)?;
        match hash.algorithm.as_str() {
            "argon2id" | "argon2i" => {}
            "argon2d" => return Err(SecretError::Argon2d),
            _ => return Err(SecretError::BadArgon2),
        }
        if hash.version.is_some_and(|version| version != 0x10 && version != 0x13) {
            return Err(SecretError::BadArgon2);
        }
        let params = argon2::Params::try_from(&hash).map_err(|_| SecretError::BadArgon2)?;
        let mut salt = [0u8; 64];
        match hash.salt.map(|text| text.decode_b64(&mut salt).map(<[u8]>::len)) {
            Some(Ok(len)) if len >= ARGON2_MIN_SALT && hash.hash.is_some() => {}
            _ => return Err(SecretError::BadArgon2),
        }
        let cost = Argon2Cost { memory_kib: params.m_cost(), passes: params.t_cost(), lanes: params.p_cost() };
        if cost.memory_kib > options.argon2_max_memory_kib {
            return Err(SecretError::Argon2Memory);
        }
        if cost.passes > options.argon2_max_passes {
            return Err(SecretError::Argon2Passes);
        }
        if cost.lanes > options.argon2_max_lanes {
            return Err(SecretError::Argon2Lanes);
        }
        Ok(Self::Argon2 { phc: phc.into(), cost })
    }

    fn bcrypt(hash: &str, options: &Options) -> Result<Self, SecretError> {
        let bytes = hash.as_bytes();
        let shaped = hash.len() == BCRYPT_LEN
            && is_bcrypt_prefix(hash)
            && bytes.get(6) == Some(&b'$')
            && bytes.get(4..6).is_some_and(|digits| digits.iter().all(u8::is_ascii_digit))
            && bytes
                .get(7..)
                .is_some_and(|rest| rest.iter().all(|&b| b.is_ascii_alphanumeric() || b == b'.' || b == b'/'));
        let cost = hash.get(4..6).and_then(|digits| digits.parse::<u32>().ok());
        let Some(cost) = cost.filter(|&c| shaped && (4..=31).contains(&c)) else {
            return Err(SecretError::BadBcrypt);
        };
        if cost > options.bcrypt_max_cost {
            return Err(SecretError::BcryptCost);
        }
        Ok(Self::Bcrypt { hash: hash.into(), cost })
    }

    fn ha1(hex: &str, algorithm: Ha1Algorithm) -> Result<Self, SecretError> {
        let key = hex_decode(hex).filter(|key| key.len() == algorithm.len()).ok_or(SecretError::BadHa1)?;
        Ok(Self::Ha1 { algorithm, key: key.into() })
    }

    fn from_file(path: &str, options: &Options) -> Result<Self, SecretError> {
        if path.is_empty() {
            return Err(SecretError::NoPath);
        }
        let path = Path::new(path);
        let full = match (&options.base_dir, path.is_relative()) {
            (Some(base), true) => base.join(path),
            _ => path.to_path_buf(),
        };
        let file = std::fs::File::open(full).map_err(|_| SecretError::FileUnreadable)?;
        let mut bytes = Vec::new();
        file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes).map_err(|_| SecretError::FileUnreadable)?;
        if bytes.len() as u64 > MAX_FILE_BYTES {
            return Err(SecretError::FileInvalid);
        }
        let text = String::from_utf8(bytes).map_err(|_| SecretError::FileInvalid)?;
        let line = text.strip_suffix('\n').map_or(text.as_str(), |t| t.strip_suffix('\r').unwrap_or(t));
        Self::parse_text(line, options)
    }

    /// The kind of this secret.
    pub fn kind(&self) -> SecretKind {
        match self {
            Self::Plain(_) => SecretKind::Plain,
            Self::Sha256(_) => SecretKind::Sha256,
            Self::Argon2 { .. } => SecretKind::Argon2,
            Self::Bcrypt { .. } => SecretKind::Bcrypt,
            Self::Ha1 { algorithm: Ha1Algorithm::Md5, .. } => SecretKind::Ha1,
            Self::Ha1 { algorithm: Ha1Algorithm::Sha256, .. } => SecretKind::Ha1Sha256,
        }
    }

    /// Whether checking it costs real work (Argon2, bcrypt): the gate of
    /// [`crate::verify::Verifier`] and the cache are for these.
    pub fn is_slow(&self) -> bool {
        matches!(self, Self::Argon2 { .. } | Self::Bcrypt { .. })
    }

    /// An estimate of one verification, in microseconds, to tell the costliest
    /// of several secrets: about 0.8 us per KiB and pass for Argon2, 60 us a
    /// doubling for bcrypt (cost 12 is about 250 ms), nothing for the rest.
    pub fn cost_estimate_us(&self) -> u64 {
        match self {
            Self::Argon2 { cost, .. } => {
                u64::from(cost.memory_kib).saturating_mul(u64::from(cost.passes)).saturating_mul(4) / 5
            }
            Self::Bcrypt { cost, .. } => 60u64.saturating_mul(1u64 << (*cost).min(40)),
            _ => 1,
        }
    }
}

/// `$2a$`, `$2b$` or `$2y$` at the start of `text`.
fn is_bcrypt_prefix(text: &str) -> bool {
    matches!(text.as_bytes().get(..4), Some([b'$', b'2', b'a' | b'b' | b'y', b'$']))
}

#[cfg(test)]
#[path = "credential_tests.rs"]
mod tests;
