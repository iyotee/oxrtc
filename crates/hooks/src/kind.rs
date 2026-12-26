//! The event catalogue: every name of `docs/HOOKS.md` section "Events".
//!
//! One macro defines the enum, its names and the list of all of them, so a
//! kind added to one is in the others. A kind nobody fires yet is still
//! here: a rule can list it, and the hook works the day its lane lands.

macro_rules! kinds {
    ($($(#[$doc:meta])* $variant:ident => $name:literal,)*) => {
        /// What happened. The wire name is [`EventKind::name`]; a name is
        /// never renamed, only added.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum EventKind {
            $($(#[$doc])* $variant,)*
        }

        impl EventKind {
            /// Every kind, in the catalogue's order.
            pub const ALL: &'static [EventKind] = &[$(EventKind::$variant,)*];

            /// The wire name (`reader.started`); for [`EventKind::External`]
            /// the prefix `external`, to which the caller's name is joined.
            #[must_use]
            pub const fn name(self) -> &'static str {
                match self {
                    $(EventKind::$variant => $name,)*
                }
            }
        }
    };
}

kinds! {
    /// The listeners are up (`restart` says it is a restart).
    ServerStarted => "server.started",
    /// Shutdown begins, before the listeners close.
    ServerStopping => "server.stopping",
    /// The engine's periodic sign of life.
    ServerKeepalive => "server.keepalive",
    /// A stream name exists (the file, the API).
    StreamCreated => "stream.created",
    /// A stream's sources were replaced.
    StreamReplaced => "stream.replaced",
    /// A stream was removed.
    StreamRemoved => "stream.removed",
    /// The stream's first running source with tracks.
    StreamAvailable => "stream.available",
    /// No source is running any more.
    StreamUnavailable => "stream.unavailable",
    /// A live source is up (parts from `available` with always-available streams).
    StreamOnline => "stream.online",
    /// No live source any more.
    StreamOffline => "stream.offline",
    /// The stream's demand went from 0 to 1.
    StreamDemand => "stream.demand",
    /// The demand is back to 0 and stayed there.
    StreamUndemand => "stream.undemand",
    /// No reader for `hooks.unwatched_seconds`.
    StreamUnwatched => "stream.unwatched",
    /// A source's state changed.
    SourceState => "source.state",
    /// N failures in a row.
    SourceFailed => "source.failed",
    /// The first running state after a failure.
    SourceRecovered => "source.recovered",
    /// A consumer of a reading kind started.
    ReaderStarted => "reader.started",
    /// A consumer of a reading kind ended.
    ReaderStopped => "reader.stopped",
    /// A session publishing into a stream opened.
    PublisherStarted => "publisher.started",
    /// A publishing session closed.
    PublisherStopped => "publisher.stopped",
    /// A connection of a connection-oriented server opened.
    ConnectionOpened => "connection.opened",
    /// That connection closed.
    ConnectionClosed => "connection.closed",
    /// A recording segment was created.
    RecordSegmentCreated => "record.segment.created",
    /// A recording segment was completed.
    RecordSegmentCompleted => "record.segment.completed",
    /// A recording started.
    RecordStarted => "record.started",
    /// A recording stopped.
    RecordStopped => "record.stopped",
    /// A hole in a recording.
    RecordHole => "record.hole",
    /// The recording disk is nearly full.
    RecordDiskLow => "record.disk_low",
    /// A recording error.
    RecordError => "record.error",
    /// Two-way audio started.
    TalkStarted => "talk.started",
    /// Two-way audio stopped.
    TalkStopped => "talk.stopped",
    /// A camera's ONVIF event.
    OnvifEvent => "onvif.event",
    /// Authentication failures from one address (coalesced).
    AuthFailed => "auth.failed",
    /// An address was banned.
    AuthBanned => "auth.banned",
    /// A listener refused connections (coalesced).
    LimitRefused => "limit.refused",
    /// A configuration was applied.
    ConfigApplied => "config.applied",
    /// A caller's own event (`POST /api/events`): `external.<name>`.
    External => "external",
}

/// Why a wire name is not an event name.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum KindError {
    /// Not in the catalogue.
    #[error("unknown event type")]
    Unknown,
    /// `external.<name>` with a name that is empty, over 64 bytes, or holds
    /// anything but lower-case letters, digits, `_` and `-`.
    #[error("bad external event name")]
    BadExternalName,
}

/// The longest `<name>` of an `external.<name>` event.
pub const EXTERNAL_NAME_MAX: usize = 64;

impl EventKind {
    /// The kind a wire name stands for, and for `external.<name>` the name.
    ///
    /// # Errors
    /// [`KindError::Unknown`] for a name outside the catalogue,
    /// [`KindError::BadExternalName`] for a malformed `external.` name.
    pub fn parse(wire: &str) -> Result<(EventKind, Option<&str>), KindError> {
        if let Some(name) = wire.strip_prefix("external.") {
            return if valid_external_name(name) {
                Ok((EventKind::External, Some(name)))
            } else {
                Err(KindError::BadExternalName)
            };
        }
        EventKind::ALL
            .iter()
            .copied()
            .find(|kind| *kind != EventKind::External && kind.name() == wire)
            .map(|kind| (kind, None))
            .ok_or(KindError::Unknown)
    }

    /// The first segment of the name (`reader`, `stream`, ...): the group a
    /// rule can select with `reader.*`.
    #[must_use]
    pub fn group(self) -> &'static str {
        let name = self.name();
        name.split_once('.').map_or(name, |(group, _)| group)
    }
}

/// Whether `name` is usable after `external.`.
#[must_use]
pub fn valid_external_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= EXTERNAL_NAME_MAX
        && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}
