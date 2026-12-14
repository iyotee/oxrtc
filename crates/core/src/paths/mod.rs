//! Path names, patterns and templates: the pure part of the paths programme
//! (names, regular-expression keys, `$G1`/`$MTX_PATH`/`$MTX_QUERY`
//! substitution). No network, no protocol: the table of path configurations,
//! the hub's resolution and the file that fills them are other steps.

pub mod fuzzing;
mod golang;
mod name;
mod pattern;
mod template;

pub use name::{
    ClientPathName, MAX_CLIENT_PATH_LEN, MAX_PLAIN_NAME_LEN, MAX_STREAM_NAME_LEN, NameError, RESERVED_PREFIX,
    StreamName, is_plain_name, is_reserved, validate_client_path, validate_stream_name,
};
pub use pattern::{
    MAX_GROUPS, MAX_PATTERN_BYTES, NEST_LIMIT, PathKey, PathPattern, PatternError, REPEAT_LIMIT, SIZE_LIMIT,
};
pub use template::{MAX_CAPTURES, MAX_EXPANSION_LEN, MAX_QUERY_LEN, PathContext, Template, TemplateError};

#[cfg(test)]
mod fuzzing_tests;
