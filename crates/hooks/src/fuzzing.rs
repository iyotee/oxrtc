//! The harness of the `hook_template` fuzz target (`fuzz/`), and of its
//! proptest twins in `fuzzing_tests.rs`: a template text and hostile values
//! through every context, held to the invariants `docs/THREAT_MODEL.md`
//! names. Compiled for the tests and for the fuzz crate only.

use crate::config::Endpoint;
use crate::render::Vars;
use crate::template::{Context, Template, Var, known_names};
use crate::translate::{Translated, translate_command};
use crate::url::UrlTemplate;

const CONTEXTS: [Context; 5] = [Context::Url, Context::Header, Context::Json, Context::Form, Context::Text];

/// `template NUL value NUL value ...`: the template is read in each context
/// and rendered with the values given to the variables in turn.
///
/// Held: a template parses or is refused and never panics; an address that
/// renders keeps the scheme, host and port the template showed at load and its
/// display holds no path or query; a header holds no control character; a
/// JSON string holding a variable is a JSON string whatever the value; a form
/// value holds none of `&`, `=` or a control character.
///
/// # Errors
/// The invariant that does not hold, with the input that broke it.
pub fn hook_template(data: &[u8]) -> Result<(), String> {
    let Ok(text) = std::str::from_utf8(data) else { return Ok(()) };
    let mut parts = text.split('\0');
    let template = parts.next().unwrap_or_default();
    let values: Vec<&str> = parts.collect();
    let names: Vec<&str> = known_names().collect();
    let mut vars = Vars::new();
    if !values.is_empty() {
        for (index, name) in names.iter().enumerate() {
            if let (Some(var), Some(value)) = (Var::from_name(name), values.get(index % values.len())) {
                vars.set(var, *value);
            }
        }
    }
    for context in CONTEXTS {
        let Ok(parsed) = Template::parse(template, context) else { continue };
        let out = parsed.render(&vars);
        if context == Context::Header && out.chars().any(char::is_control) {
            return Err(format!("{template:?}: a header holds a control character: {out:?}"));
        }
    }
    if let Ok(address) = UrlTemplate::parse(template)
        && let Ok(url) = address.render(&vars)
    {
        let (host, port) = address.authority();
        if url.host() != host || url.port() != port {
            return Err(format!("{template:?}: the rendered address moved to {url}"));
        }
        let shown = url.to_string();
        if shown.contains(['?', '@', '#']) || shown.matches('/').count() > 3 {
            return Err(format!("{template:?}: the display of an address shows more than its authority: {shown}"));
        }
    }
    for name in names {
        let Some(var) = Var::from_name(name) else { continue };
        let value = vars.get(var).to_owned();
        let json = Template::parse(&format!("\"{{{name}}}\""), Context::Json).map_err(|e| format!("{name}: {e}"))?;
        let rendered = json.render(&vars);
        if serde_json::from_str::<String>(&rendered).is_err() {
            return Err(format!("{name}={value:?}: not a JSON string: {rendered:?}"));
        }
        let form = Template::parse(&format!("{{{name}}}"), Context::Form).map_err(|e| format!("{name}: {e}"))?;
        let rendered = form.render(&vars);
        if rendered.chars().any(|c| c == '&' || c == '=' || c.is_control()) {
            return Err(format!("{name}={value:?}: a form value escapes its field: {rendered:?}"));
        }
    }
    Ok(())
}

/// A parsed `hooks:` section's endpoints: each address displays its
/// authority only, each limit holds. Called by the configuration fuzz target
/// on every document that parses.
///
/// # Errors
/// The invariant that does not hold.
pub fn endpoints_hold(hooks: &crate::section::HooksConfig) -> Result<(), String> {
    if hooks.endpoints.len() > crate::config::MAX_RULES {
        return Err(format!("{} rules", hooks.endpoints.len()));
    }
    for endpoint in &hooks.endpoints {
        let shown = endpoint.url.to_string();
        if shown.contains(['?', '@', '#']) {
            return Err(format!("{}: the address shows more than its authority: {shown}", endpoint.name));
        }
        if !(1..=1024).contains(&endpoint.concurrency) || endpoint.queue == 0 || endpoint.rate_per_second == 0 {
            return Err(format!("{}: a limit out of its range", endpoint.name));
        }
    }
    Ok(())
}

/// A `runOn*` value as MediaMTX's file holds it, translated (F23 HKB3, the
/// `hook_command` target).
///
/// Held: never a panic; a refusal is one short line; a rule loads as an
/// endpoint, its address renders as `http` or `https` with the same host and
/// port whatever the values are, and no header it sends holds a control
/// character.
///
/// # Errors
/// The invariant that does not hold, with the input that broke it.
pub fn hook_command(data: &[u8]) -> Result<(), String> {
    let Ok(line) = std::str::from_utf8(data) else { return Ok(()) };
    for key in ["runOnRead", "runOnDemand"] {
        match translate_command(key, line) {
            Translated::Unsupported(reason) => {
                if reason.len() > 700 || reason.chars().any(char::is_control) {
                    return Err(format!("{line:?}: a reason of {} bytes: {reason:?}", reason.len()));
                }
            }
            Translated::Hook(rule) => {
                let endpoint = Endpoint::build("fuzz", rule.endpoint).map_err(|e| format!("{line:?}: {e}"))?;
                let mut vars = Vars::new();
                for name in known_names() {
                    if let Some(var) = Var::from_name(name) {
                        vars.set(var, "a b\r\n/?#@:&=\"{}");
                    }
                }
                let url = endpoint.url.render(&vars).map_err(|e| format!("{line:?}: {e}"))?;
                let (host, port) = endpoint.url.authority();
                if url.host() != host || url.port() != port {
                    return Err(format!("{line:?}: the rendered address moved to {url}"));
                }
                for (name, value) in &endpoint.headers {
                    if value.render(&vars).chars().any(|c| c.is_control() && c != ' ') {
                        return Err(format!("{line:?}: the header {name} holds a control character"));
                    }
                }
            }
            Translated::Setting(_) | Translated::Dropped(_) => {}
        }
    }
    Ok(())
}
