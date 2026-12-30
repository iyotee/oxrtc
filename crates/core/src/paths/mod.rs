//! Path names, patterns, templates and the table of path configurations: the
//! pure part of the paths programme (names, regular-expression keys,
//! `$G1`/`$MTX_PATH`/`$MTX_QUERY` substitution, [`PathConf`], the immutable
//! [`PathTable`] with MediaMTX's way of finding an entry, and the
//! [`ReloadPlan`] between two tables). No network, no protocol: the hub's
//! resolution and the file that fills the table are other steps.

mod capture;
mod conf;
mod diff;
mod family;
pub mod fuzzing;
mod golang;
mod name;
mod pattern;
mod route;
mod table;
mod table_fuzzing;
mod template;

pub use name::{
    ClientPathName, MAX_CLIENT_PATH_LEN, MAX_PLAIN_NAME_LEN, MAX_STREAM_NAME_LEN, NameError, RESERVED_PREFIX,
    StreamName, is_plain_name, is_reserved, validate_client_path, validate_stream_name,
};
pub use pattern::{
    MAX_GROUPS, MAX_PATTERN_BYTES, NEST_LIMIT, PathKey, PathPattern, PatternError, REPEAT_LIMIT, SIZE_LIMIT,
};
pub use route::{RouteTail, RtspTarget, TargetError, rtsp_target, split_route_tail};
pub use template::{MAX_CAPTURES, MAX_EXPANSION_LEN, MAX_QUERY_LEN, PathContext, Template, TemplateError};

#[cfg(test)]
mod fuzzing_tests;

pub use capture::{CaptureHost, CaptureHostError, CaptureHosts, MAX_CAPTURE_HOSTS};
pub use conf::{
    ConfError, MAX_DELAY, MAX_SLOT_WEIGHT, MAX_SLOTS, MAX_SOURCES, PathConf, PathDefaults, PathPartial, SourceKind,
};
pub use diff::{Change, EntryChange, ReloadPlan, classify};
pub use family::{Family, FamilyValue, Secret, Slot};
pub use table::{
    Effective, EntryError, Found, MAX_ENTRIES, NotConfigured, PathEntry, PathTable, PathTables, TableError, Via,
};
