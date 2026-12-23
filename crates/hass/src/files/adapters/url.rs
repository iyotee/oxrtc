//! The few URL operations an adapter needs, on text: no URL crate, because
//! the address stays as the operator wrote it (a URL parser would normalise it,
//! and Home Assistant's own `yarl` does not touch what it was given either,
//! beyond the user information it is asked to set).

/// `text` with everything but the unreserved characters (`A-Z a-z 0-9 - . _
/// ~`) percent-encoded. Python's `urllib.parse.quote`, which Home Assistant's
/// foscam integration uses, leaves `/` alone; here it is encoded too, because
/// a user name holding one breaks the address it is put in.
pub(super) fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push('%');
            out.extend(
                [byte >> 4, byte & 15]
                    .map(|nibble| char::from_digit(u32::from(nibble), 16).unwrap_or('0').to_ascii_uppercase()),
            );
        }
    }
    out
}

/// The scheme of `url`, lower-cased, when it has one.
pub(super) fn scheme(url: &str) -> Option<String> {
    let (scheme, _) = url.split_once(':')?;
    (!scheme.is_empty() && scheme.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.')))
        .then(|| scheme.to_ascii_lowercase())
}

/// Whether `text` holds a Jinja expression, statement or comment: Home
/// Assistant renders such a text before using it, and only it can.
pub(super) fn is_template(text: &str) -> bool {
    text.contains("{{") || text.contains("{%") || text.contains("{#")
}

/// Where the authority of an absolute `url` (`scheme://authority/...`) starts
/// and ends, or nothing when it is not absolute or has no host.
fn authority(url: &str) -> Option<(usize, usize)> {
    let start = url.find("://")? + 3;
    let rest = url.get(start..)?;
    let end = start + rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = url.get(start..end)?;
    let host = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
    (!host.is_empty()).then_some((start, end))
}

/// Whether `url` is absolute and already carries user information.
pub(super) fn has_userinfo(url: &str) -> bool {
    authority(url).and_then(|(start, end)| url.get(start..end)).is_some_and(|a| a.contains('@'))
}

/// `url` with `user` and `password` (each percent-encoded here) set in its user
/// information, the way yarl's `with_user` and `with_password` do: one that is
/// not given keeps what the URL already had. A URL that is not absolute is
/// given back as it was.
pub(super) fn with_userinfo(url: &str, user: Option<&str>, password: Option<&str>) -> String {
    let Some((start, end)) = authority(url) else { return url.to_owned() };
    let (Some(head), Some(authority), Some(tail)) = (url.get(..start), url.get(start..end), url.get(end..)) else {
        return url.to_owned();
    };
    let (old, host) = authority.rsplit_once('@').map_or(("", authority), |(old, host)| (old, host));
    let (old_user, old_password) = match old.split_once(':') {
        Some((user, password)) => (user, Some(password)),
        None => (old, None),
    };
    let user = user.map_or_else(|| old_user.to_owned(), quote);
    let password = password.map(quote).or_else(|| old_password.map(str::to_owned));
    let mut out = String::with_capacity(url.len() + 16);
    out.push_str(head);
    out.push_str(&user);
    if let Some(password) = password {
        out.push(':');
        out.push_str(&password);
    }
    out.push('@');
    out.push_str(host);
    out.push_str(tail);
    out
}

/// `url` with the option `#name=value` (`#name` when `value` is empty) after
/// the ones it has.
pub(super) fn with_fragment(url: &str, name: &str, value: &str) -> String {
    if value.is_empty() { format!("{url}#{name}") } else { format!("{url}#{name}={value}") }
}
