//! Serving a camera from Home Assistant's files: the address a file holds,
//! run as a child source.
//!
//! The decision is made at each run, never at build: the files are looked at
//! again (a stat of three files, a reading only when one moved), the name is
//! resolved, and the address found is built through [`FactoryCtx::child`] with
//! the options of the `hass:` source added. A stream whose address changed in
//! Home Assistant is therefore followed by its next connection, with neither
//! server restarted and the stream not rebuilt; go2rtc 1.9.15 reads the files
//! once at start.

use std::sync::{Arc, Mutex};

use oxrtc_core::{FactoryCtx, ProducerSink, SourceDriver, SourceError, SourceSpec, SpecError};
use tokio_util::sync::CancellationToken;

use crate::resolve::{carried, with_options};
use crate::seam::{Found, Resolution, StaticSources};

/// What a run does with the name it was given.
pub(crate) enum Decision {
    /// Run the address the files hold.
    Static(Found),
    /// The files cannot serve it: the live API may.
    Live,
    /// Nothing can serve it; the reason is the source's error.
    Refused(SourceError),
}

/// Looks `name` up in `files` (read again first if they changed) and says who
/// serves it. `live_ok` is whether the live API is configured and allowed.
pub(crate) async fn decide(files: &Arc<dyn StaticSources>, name: &str, live_ok: bool) -> Decision {
    let reader = files.clone();
    // A reading is blocking I/O of at most a few MiB: not on a runtime thread.
    if tokio::task::spawn_blocking(move || reader.refresh()).await.is_err() {
        tracing::warn!("hass: reading Home Assistant's files was cut short");
    }
    let refuse = |why: String| Decision::Refused(SourceError::Declined(why));
    match files.lookup(name) {
        Resolution::Found(found) => Decision::Static(found),
        Resolution::NotFound { .. } | Resolution::Unavailable(_) if live_ok => Decision::Live,
        Resolution::NeedsLive { .. } if live_ok => Decision::Live,
        Resolution::NotFound { near } => {
            let hint = if near.is_empty() { String::new() } else { format!("; did you mean {}?", near.join(", ")) };
            refuse(format!("no camera named {name:?} in Home Assistant's files{hint}"))
        }
        Resolution::Unavailable(why) | Resolution::Ambiguous(why) | Resolution::Unsupported(why) => refuse(why),
        Resolution::NeedsLive { entity_id, reason } => refuse(format!(
            "{} needs the live API: set hass.url and hass.token ({reason})",
            entity_id.as_deref().unwrap_or(name)
        )),
    }
}

/// Runs the address of `found` as a child source until it ends. Its failure is
/// this source's, and cancelling this source cancels it.
pub(crate) async fn run(
    found: &Found,
    source: &SourceSpec,
    ctx: &FactoryCtx,
    current: &Mutex<Option<Arc<dyn SourceDriver>>>,
    sink: ProducerSink,
    cancel: CancellationToken,
) -> Result<(), SourceError> {
    let declined = |why: String| SourceError::Declined(why);
    let address = with_options(&found.spec, &carried(source)).map_err(|e| declined(e.to_string()))?;
    if address.scheme() == "hass" {
        return Err(declined(format!("{}: a file's address cannot itself be a hass: source", found.title)));
    }
    let child = ctx.child(&address).map_err(|error| match error {
        SpecError::UnknownScheme(scheme) => {
            declined(format!("{scheme}: not served by this build (the address of {})", found.title))
        }
        other => declined(format!("{}: {other}", found.title)),
    })?;
    set(current, Some(child.clone()));
    let result = child.run(sink, cancel).await;
    set(current, None);
    result
}

fn set(current: &Mutex<Option<Arc<dyn SourceDriver>>>, child: Option<Arc<dyn SourceDriver>>) {
    match current.lock() {
        Ok(mut slot) => *slot = child,
        Err(poisoned) => *poisoned.into_inner() = child,
    }
}
