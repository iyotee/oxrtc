//! A compact JWS taken apart: `header.payload.signature`, each part base64url
//! without padding, with every bound checked before any of it is decoded.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

use super::json::{self, JsonError};

/// The longest token read, in bytes. A permissions claim of a few dozen rules
/// fits in a tenth of it.
pub const MAX_TOKEN_BYTES: usize = 16 * 1024;
/// The longest header read, in bytes, once decoded.
pub const MAX_HEADER_BYTES: usize = 1024;
/// The longest `kid` kept, in bytes.
pub const MAX_KID_BYTES: usize = 256;

/// Why a token was refused before its signature was looked at. Never quotes
/// the token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TokenError {
    /// More than [`MAX_TOKEN_BYTES`].
    #[error("token is too large")]
    TooLarge,
    /// Not three base64url parts.
    #[error("token is malformed")]
    Malformed,
    /// A header larger than [`MAX_HEADER_BYTES`] once decoded.
    #[error("token header is too large")]
    HeaderTooLarge,
    /// A header that is not one JSON object without a repeated key.
    #[error("token header is not a valid JSON object")]
    HeaderInvalid,
    /// `alg` absent or not a string.
    #[error("token header has no alg")]
    NoAlg,
    /// `kid` or `typ` present and not a string, or a `kid` that is too long or
    /// holds control characters.
    #[error("token header kid or typ is invalid")]
    HeaderField,
    /// A `crit` header: oxrtc understands no critical extension, so a token
    /// that insists on one cannot be verified (RFC 7515 4.1.11).
    #[error("token header carries a critical extension")]
    Critical,
}

/// What a token's header says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    /// The `alg` as written: not yet checked against any list.
    pub alg: String,
    /// The `kid`, when there is one.
    pub kid: Option<String>,
    /// The `typ`, when there is one. Not enforced: identity servers disagree
    /// (`JWT`, `at+jwt`, none).
    pub typ: Option<String>,
}

/// A token taken apart. The signing input is the text before the last dot.
#[derive(Debug)]
pub struct Parts<'a> {
    /// The decoded header.
    pub header: Header,
    /// The decoded payload: JSON, not yet read.
    pub payload: Vec<u8>,
    /// What the signature covers: the first two parts and the dot between.
    pub signing_input: &'a str,
    /// The decoded signature.
    pub signature: Vec<u8>,
}

fn decode(part: &str) -> Result<Vec<u8>, TokenError> {
    URL_SAFE_NO_PAD.decode(part).map_err(|_| TokenError::Malformed)
}

fn text_field(value: Option<&serde_json::Value>) -> Result<Option<String>, TokenError> {
    match value {
        None => Ok(None),
        Some(serde_json::Value::String(text)) if text.len() <= MAX_KID_BYTES && !text.chars().any(char::is_control) => {
            Ok(Some(text.clone()))
        }
        Some(_) => Err(TokenError::HeaderField),
    }
}

/// Splits and decodes `token`.
pub fn split(token: &str) -> Result<Parts<'_>, TokenError> {
    if token.len() > MAX_TOKEN_BYTES {
        return Err(TokenError::TooLarge);
    }
    let mut pieces = token.split('.');
    let (Some(header), Some(payload), Some(signature), None) =
        (pieces.next(), pieces.next(), pieces.next(), pieces.next())
    else {
        return Err(TokenError::Malformed);
    };
    if header.is_empty() || payload.is_empty() {
        return Err(TokenError::Malformed);
    }
    // the decoded header is no larger than its base64 text, so the bound is
    // checked before the decode allocates
    if header.len() > MAX_HEADER_BYTES.div_ceil(3) * 4 {
        return Err(TokenError::HeaderTooLarge);
    }
    let header_bytes = decode(header)?;
    if header_bytes.len() > MAX_HEADER_BYTES {
        return Err(TokenError::HeaderTooLarge);
    }
    let object = json::parse_object(&header_bytes).map_err(|_: JsonError| TokenError::HeaderInvalid)?;
    if object.contains_key("crit") {
        return Err(TokenError::Critical);
    }
    let Some(serde_json::Value::String(alg)) = object.get("alg") else { return Err(TokenError::NoAlg) };
    let header = Header { alg: alg.clone(), kid: text_field(object.get("kid"))?, typ: text_field(object.get("typ"))? };
    let signing_input_len = token.len() - signature.len() - 1;
    Ok(Parts {
        header,
        payload: decode(payload)?,
        signing_input: token.get(..signing_input_len).ok_or(TokenError::Malformed)?,
        signature: decode(signature)?,
    })
}

#[cfg(test)]
#[path = "token_tests.rs"]
mod tests;
