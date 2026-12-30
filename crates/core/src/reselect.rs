//! The sources a reader's lost media are resolved to again (D67).

use std::sync::Arc;

use futures_util::stream::{FuturesUnordered, StreamExt as _};
use tokio::time::Instant;

use crate::error::SubscribeError;
use crate::select::{self, Pick};
use crate::stream::{Source, Stream};
use crate::want::Want;

/// Chooses sources for `want` in `stream`, for a reader whose media were lost.
///
/// Lost because the stream's sources were replaced (`swapped`), the reader is
/// not ended for a source that has not answered yet: the choice starts again
/// when the sources are replaced once more, and is made again `backoff_max`
/// after an attempt that found nothing, while some source could still turn out
/// to hold what is wanted.
pub(crate) async fn reselect(
    stream: Arc<Stream>,
    want: Want,
    feeds_transcode: bool,
    swapped: bool,
) -> Result<Vec<Pick>, SubscribeError> {
    loop {
        let sources = stream.sources();
        let deadline = Instant::now() + stream.track_timeouts().0;
        if !swapped {
            return stream.select(&want, feeds_transcode, deadline).await;
        }
        let picked = tokio::select! {
            biased;
            () = retired(&sources) => continue,
            picked = stream.select(&want, feeds_transcode, deadline) => picked,
        };
        match picked {
            Err(SubscribeError::NoMatchingSource) if select::may_still_serve(&stream, &want, feeds_transcode) => {}
            other => return other,
        }
        tokio::select! {
            () = retired(&sources) => {}
            () = tokio::time::sleep(stream.limits.get().backoff_max) => {}
        }
    }
}

/// Resolves when a source of `sources` still running now is stopped for good
/// (the list was replaced); never for a list with none.
async fn retired(sources: &[Source]) {
    let mut stopped: FuturesUnordered<_> = sources
        .iter()
        .filter_map(|source| match source {
            Source::Slot(slot) if !slot.is_retired() => Some(slot.retired_token().cancelled_owned()),
            _ => None,
        })
        .collect();
    if stopped.next().await.is_none() {
        std::future::pending::<()>().await;
    }
}
