//! The options of a `curl` or `wget` line that are part of the request, and
//! the refusal of every other one ([`crate::translate`]).
//!
//! Only what decides the bytes sent or how long they may take is carried
//! over: the method, headers, data, address and timeouts, and the retry
//! count. An option that reads or writes a file, changes where the request
//! goes, lowers TLS or holds a password is refused by name; an option that
//! only changes what is printed is ignored. No argument is ever quoted back.

use crate::config::{Method, RawEndpoint, limits};
pub(crate) use crate::curl_args::Refused;
use crate::curl_args::{Arg, because};
use crate::split::split;

/// A request and what differs from the command.
pub(crate) struct Request {
    pub(crate) endpoint: RawEndpoint,
    pub(crate) notes: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Program {
    Curl,
    Wget,
}

fn program(word: &str) -> Option<Program> {
    let base = word.rsplit(['/', '\\']).next().unwrap_or(word);
    let base = base.to_ascii_lowercase();
    match base.strip_suffix(".exe").unwrap_or(&base) {
        "curl" => Some(Program::Curl),
        "wget" => Some(Program::Wget),
        _ => None,
    }
}

/// Whether a shell would have read this unquoted word as more than a word.
fn is_operator(word: &str) -> bool {
    matches!(word, "|" | "||" | "&&" | ";" | "&" | "<" | "<<")
        || word.starts_with('>')
        || word.starts_with("1>")
        || word.starts_with("2>")
        || word.starts_with("&>")
        || word.starts_with('|')
}

/// Everything the options said, before it is made into an endpoint.
#[derive(Default)]
struct Line {
    method: Option<String>,
    headers: Vec<Arg>,
    data: Vec<Arg>,
    urls: Vec<Arg>,
    timeout: Option<f64>,
    connect: Option<f64>,
    retries: Option<u32>,
    json: bool,
    globoff: bool,
    notes: Vec<String>,
}

/// Reads a command line; `None` for a line of no words.
pub(crate) fn read(value: &str) -> Result<Option<Request>, Refused> {
    let words = split(value).map_err(|e| Refused::Because(e.to_owned()))?;
    let mut words = words.into_iter();
    let Some(first) = words.next() else { return Ok(None) };
    let program = program(&first.text).ok_or(Refused::Program)?;
    let mut args = Vec::new();
    for word in words {
        if word.plain && is_operator(&word.text) {
            return because("a pipe, a redirect or a second command needs a shell, and there is none");
        }
        if word.substitution {
            return because("a command substitution needs a shell, and there is none");
        }
        args.push(Arg::expand(&word.text)?);
    }
    let mut line = Line::default();
    let mut args = args.into_iter();
    let mut options = true;
    while let Some(arg) = args.next() {
        if !options || !arg.starts_with("-") || arg.literal() == Some("-") {
            line.urls.push(arg);
        } else if arg.literal() == Some("--") {
            options = false;
        } else {
            match program {
                Program::Curl => line.curl(&arg, &mut args)?,
                Program::Wget => line.wget(&arg, &mut args)?,
            }
        }
    }
    line.request(program).map(Some)
}

/// The value of an option: attached to it, else the next word.
fn value_of(attached: Option<Arg>, rest: &mut impl Iterator<Item = Arg>) -> Result<Arg, Refused> {
    attached.or_else(|| rest.next()).ok_or_else(|| Refused::Because("an option without its value".to_owned()))
}

fn seconds(arg: &Arg) -> Result<f64, Refused> {
    arg.literal()
        .and_then(|t| t.parse::<f64>().ok())
        .filter(|s| s.is_finite() && *s >= 0.0)
        .ok_or_else(|| Refused::Because("a time that is not a number of seconds".to_owned()))
}

fn count(arg: &Arg) -> Result<u32, Refused> {
    arg.literal()
        .and_then(|t| t.parse::<u32>().ok())
        .ok_or_else(|| Refused::Because("a retry count that is not a number".to_owned()))
}

/// Why a curl or wget option cannot be part of a web hook.
fn refusal(option: &str) -> Refused {
    let why = match option {
        "-k" | "--insecure" | "--no-check-certificate" => "TLS checking is set per endpoint (tls.insecure)",
        "-u" | "--user" | "--password" | "--http-user" | "--http-password" => {
            "a password goes in an environment variable (headers_env: Authorization)"
        }
        "-L" | "--location" => "a web hook never follows a redirect: write the final address",
        "-x" | "--proxy" => "a web hook uses no proxy",
        "-o" | "-O" | "--output" | "--output-document" | "-T" | "--upload-file" | "-F" | "--form" => {
            "it reads or writes a file"
        }
        _ => "this option is not one a web hook can carry",
    };
    // The option's name only: an attached value may be a credential.
    let name = option.split('=').next().unwrap_or(option);
    let shown = name.len() <= 24 && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    let name = if shown { name } else { "an option" };
    Refused::Because(format!("{name} is refused: {why}"))
}

impl Line {
    fn curl(&mut self, arg: &Arg, rest: &mut impl Iterator<Item = Arg>) -> Result<(), Refused> {
        let head = arg.head().to_owned();
        if head.starts_with("--") {
            return match arg.literal().unwrap_or(&head) {
                "--silent"
                | "--show-error"
                | "--fail"
                | "--fail-with-body"
                | "--verbose"
                | "--no-progress-meter"
                | "--ipv4" => Ok(()),
                "--globoff" => {
                    self.globoff = true;
                    Ok(())
                }
                "--request" => self.set_method(&value_of(None, rest)?),
                "--header" => {
                    self.headers.push(value_of(None, rest)?);
                    Ok(())
                }
                "--data" | "--data-ascii" | "--data-binary" => self.push_data(value_of(None, rest)?, true),
                "--data-raw" => self.push_data(value_of(None, rest)?, false),
                "--json" => {
                    self.json = true;
                    self.push_data(value_of(None, rest)?, true)
                }
                "--max-time" => {
                    self.timeout = Some(seconds(&value_of(None, rest)?)?);
                    Ok(())
                }
                "--connect-timeout" => {
                    self.connect = Some(seconds(&value_of(None, rest)?)?);
                    Ok(())
                }
                "--retry" => {
                    self.retries = Some(count(&value_of(None, rest)?)?);
                    Ok(())
                }
                "--url" => {
                    self.urls.push(value_of(None, rest)?);
                    Ok(())
                }
                "--output" => discard(&value_of(None, rest)?, "--output"),
                other => Err(refusal(other)),
            };
        }
        // A cluster of short flags, the last one maybe with its value attached.
        let mut at = 1;
        while let Some(&flag) = head.as_bytes().get(at) {
            at += 1;
            let attached = || arg.after(at);
            match flag {
                b's' | b'S' | b'f' | b'v' | b'4' | b'q' => continue,
                b'g' => self.globoff = true,
                b'X' => return self.set_method(&value_of(attached(), rest)?),
                b'H' => {
                    self.headers.push(value_of(attached(), rest)?);
                    return Ok(());
                }
                b'd' => return self.push_data(value_of(attached(), rest)?, true),
                b'm' => {
                    self.timeout = Some(seconds(&value_of(attached(), rest)?)?);
                    return Ok(());
                }
                b'A' => {
                    value_of(attached(), rest)?;
                    self.note("the user agent is oxrtc's own");
                    return Ok(());
                }
                b'o' => return discard(&value_of(attached(), rest)?, "-o"),
                other => return Err(refusal(&format!("-{}", char::from(other)))),
            }
        }
        Ok(())
    }

    fn wget(&mut self, arg: &Arg, rest: &mut impl Iterator<Item = Arg>) -> Result<(), Refused> {
        let head = arg.head().to_owned();
        if head.starts_with("--") {
            let (name, attached) = match head.split_once('=') {
                Some((name, _)) => (name, arg.after(name.len() + 1)),
                None => (arg.literal().unwrap_or(&head), None),
            };
            return match name {
                "--quiet" | "--no-verbose" | "--server-response" | "--inet4-only" => Ok(()),
                "--header" => {
                    self.headers.push(value_of(attached, rest)?);
                    Ok(())
                }
                "--method" => self.set_method(&value_of(attached, rest)?),
                "--post-data" => {
                    self.method.get_or_insert_with(|| "POST".to_owned());
                    self.push_data(value_of(attached, rest)?, false)
                }
                "--body-data" => self.push_data(value_of(attached, rest)?, false),
                "--timeout" => {
                    self.timeout = Some(seconds(&value_of(attached, rest)?)?);
                    Ok(())
                }
                "--tries" => {
                    let tries = count(&value_of(attached, rest)?)?;
                    self.tries(tries);
                    Ok(())
                }
                "--user-agent" => {
                    value_of(attached, rest)?;
                    self.note("the user agent is oxrtc's own");
                    Ok(())
                }
                "--output-document" => discard(&value_of(attached, rest)?, "--output-document"),
                other => Err(refusal(other)),
            };
        }
        if head == "-nv" {
            return Ok(());
        }
        let mut at = 1;
        while let Some(&flag) = head.as_bytes().get(at) {
            at += 1;
            let attached = || arg.after(at);
            match flag {
                b'q' | b'S' | b'4' => continue,
                b'O' => return discard(&value_of(attached(), rest)?, "-O"),
                b'T' => {
                    self.timeout = Some(seconds(&value_of(attached(), rest)?)?);
                    return Ok(());
                }
                b't' => {
                    let tries = count(&value_of(attached(), rest)?)?;
                    self.tries(tries);
                    return Ok(());
                }
                b'U' => {
                    value_of(attached(), rest)?;
                    self.note("the user agent is oxrtc's own");
                    return Ok(());
                }
                other => return Err(refusal(&format!("-{}", char::from(other)))),
            }
        }
        Ok(())
    }

    /// wget's tries: the first one and the retries; 0 is for ever.
    fn tries(&mut self, tries: u32) {
        self.retries = Some(if tries == 0 { limits::RETRIES.2 } else { tries - 1 });
    }

    fn note(&mut self, text: &str) {
        self.notes.push(text.to_owned());
    }

    fn set_method(&mut self, arg: &Arg) -> Result<(), Refused> {
        let word = arg.literal().filter(|w| Method::WORDS.contains(w));
        let Some(word) = word else { return because("a method other than POST, PUT, PATCH or GET") };
        self.method = Some(word.to_owned());
        Ok(())
    }

    /// `at_reads` is whether a leading `@` names a file to read.
    fn push_data(&mut self, arg: Arg, at_reads: bool) -> Result<(), Refused> {
        if at_reads && arg.starts_with("@") {
            return because("data read from a file (@) is not read");
        }
        self.data.push(arg);
        Ok(())
    }

    fn request(mut self, program: Program) -> Result<Request, Refused> {
        let urls = std::mem::take(&mut self.urls);
        let [url] = urls.as_slice() else {
            return because(if urls.is_empty() {
                "no http or https address"
            } else {
                "more than one address (or a shell's syntax, and there is no shell)"
            });
        };
        let mut endpoint = RawEndpoint { url: Some(self.address(url, program)?), ..RawEndpoint::default() };
        let mut content_type = None;
        let headers = std::mem::take(&mut self.headers);
        for header in &headers {
            let Some((name, value)) = header.header() else {
                return because("a header that is not `Name: value` (a file, or a header to remove)");
            };
            if name.eq_ignore_ascii_case("content-type") {
                content_type = Some(value.text()?);
            } else if name.eq_ignore_ascii_case("user-agent") {
                self.note("the user agent is oxrtc's own");
            } else if value.is_empty() {
                return because("a header with no value (it removes one the program adds)");
            } else if let Some(variable) = value.environment() {
                endpoint.headers_env.push((name, variable));
            } else {
                endpoint.headers.push((name, value.template()?));
            }
        }
        if self.json {
            content_type.get_or_insert_with(|| "application/json".to_owned());
            let accept = |n: &String| n.eq_ignore_ascii_case("accept");
            if !endpoint.headers.iter().chain(&endpoint.headers_env).any(|(n, _)| accept(n)) {
                endpoint.headers.push(("Accept".to_owned(), "application/json".to_owned()));
            }
        }
        let has_data = !self.data.is_empty();
        let method = self.method.take().unwrap_or_else(|| if has_data { "POST" } else { "GET" }.to_owned());
        let method = Method::parse(&method).ok_or_else(|| Refused::Because("an unknown method".to_owned()))?;
        endpoint.method = Some(method);
        if has_data {
            if method == Method::Get {
                return because("a GET with data");
            }
            // curl joins several --data with `&`; --json joins them as they are.
            let glue = if self.json { "" } else { "&" };
            let parts = self.data.iter().map(Arg::template).collect::<Result<Vec<_>, _>>()?;
            endpoint.body = Some("template".to_owned());
            endpoint.body_template = Some(parts.join(glue));
            endpoint.content_type =
                Some(content_type.unwrap_or_else(|| "application/x-www-form-urlencoded".to_owned()));
        } else {
            if content_type.is_some() {
                self.note("a Content-Type with no data is not sent");
            }
            endpoint.body = Some("none".to_owned());
        }
        self.bounds(&mut endpoint);
        Ok(Request { endpoint, notes: self.notes })
    }

    /// The address as a template.
    fn address(&mut self, url: &Arg, program: Program) -> Result<String, Refused> {
        let mut url = url.clone();
        if url.cut_fragment() {
            self.note("the #fragment of the address is never sent");
        }
        if program == Program::Curl && !self.globoff && url.globs() {
            return because("curl expands { } and [ ] in an address into several requests (or pass -g)");
        }
        let text = url.template()?;
        let lower = text.get(..8).unwrap_or(&text).to_ascii_lowercase();
        Ok(if lower.starts_with("http://") || lower.starts_with("https://") {
            text
        } else if text.contains("://") {
            return because("an address that is not http or https");
        } else {
            format!("http://{text}")
        })
    }

    /// Timeouts and retries, held to the ranges an endpoint takes.
    fn bounds(&mut self, endpoint: &mut RawEndpoint) {
        let millis = |seconds: f64, range: limits::Range| {
            // The cast saturates, and the clamp holds it to the range.
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let ms = (seconds * 1000.0).round() as u32;
            (ms.clamp(range.1, range.2), ms < range.1 || ms > range.2)
        };
        if let Some(seconds) = self.timeout.take() {
            if seconds == 0.0 {
                self.note("no time limit (0) is not offered: the default limit applies");
            } else {
                let (ms, moved) = millis(seconds, limits::TIMEOUT_MS);
                if moved {
                    self.note("the timeout is held to the range of timeout_ms");
                }
                endpoint.timeout_ms = Some(ms);
            }
        }
        let timeout = endpoint.timeout_ms.unwrap_or(limits::TIMEOUT_MS.0);
        if let Some(seconds) = self.connect.take().filter(|s| *s > 0.0) {
            endpoint.connect_timeout_ms = Some(millis(seconds, limits::CONNECT_TIMEOUT_MS).0.min(timeout));
        } else if timeout < limits::CONNECT_TIMEOUT_MS.0 {
            endpoint.connect_timeout_ms = Some(timeout);
        }
        if let Some(retries) = self.retries.take() {
            if retries > limits::RETRIES.2 {
                self.note("the retries are held to the most an endpoint takes");
            }
            endpoint.retries = Some(retries.min(limits::RETRIES.2));
        }
    }
}

/// An output option is harmless only when it throws the answer away.
fn discard(target: &Arg, option: &str) -> Result<(), Refused> {
    match target.literal() {
        Some("/dev/null" | "NUL" | "nul" | "-") => Ok(()),
        _ => Err(refusal(option)),
    }
}
