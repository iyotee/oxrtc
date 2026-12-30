//! Sans-I/O ONVIF codec (F18 OVA1, D97): XML, SOAP, faults and, in the steps
//! that follow this one, WS-Security, the typed Device, Media, Media2,
//! Imaging, PTZ, Events and WS-Discovery messages. No socket, no clock, no
//! dependency on `oxrtc-core`: like `crates/mp4`, this crate is read by the
//! protocol crates that do have one (`oxrtc-onvif-client`, `oxrtc-onvif-server`,
//! `oxrtc-wsd`), never the other way around.
//!
//! This step lays the foundation the other three streams of the plan (the
//! camera-facing client, oxrtc's own device, WS-Discovery) code against:
//!
//! - [`xml`]: a bounded pull parser over `&[u8]` (UTF-8 and ISO-8859-1, never
//!   UTF-16; no DOCTYPE, so no external entity and no entity expansion).
//! - [`tree`]: a small bounded tree built on it, with the namespace-aware
//!   helpers `first_child`, `find_path`, `text_of` and `attr`.
//! - [`writer`]: the matching writer, with the fixed ONVIF prefix set.
//! - [`soap`]: the SOAP 1.1/1.2 envelope (parse and build).
//! - [`fault`]: SOAP faults, in both versions, with the ONVIF subcodes.
//! - [`wsse`]: WS-Security `UsernameToken`: parse, build and verify, with a
//!   bounded nonce cache.
//! - [`op`], [`value`]: the typed-message trait and what every typed parser
//!   shares; [`device`], [`media`], [`media2`] (with [`profile`], [`config`],
//!   [`encoder`]) are the typed Device, Media and Media2 messages, and [`uri`]
//!   the surgery on the addresses they carry.
//! - [`imaging`] (with [`imaging_settings`]), [`ptz`] (with [`ptz_presets`],
//!   [`ptz_nodes`], [`ptz_types`]) and [`events`] (with [`notification`],
//!   [`topic_set`], [`wsn`], [`topics`]) are the typed Imaging, PTZ and Events
//!   messages; [`duration`] reads their `xs:duration`s.
//! - [`clock`]: the device's clock (`GetSystemDateAndTime`, POSIX `TZ`) and
//!   the offset a client applies to the `Created` time of its tokens.
//! - [`wsd`], [`wsd_device`], [`scope`], [`match_rules`]: the WS-Discovery
//!   datagrams, what they say about a device, ONVIF's scopes and the matching
//!   rules of a Probe.

pub mod clock;
pub mod config;
pub mod device;
pub mod device_net;
pub mod device_sys;
pub mod device_time;
pub mod duration;
pub mod encoder;
pub mod events;
pub mod fault;
pub mod imaging;
pub mod imaging_settings;
pub mod match_rules;
pub mod media;
pub mod media2;
pub mod media2_cfg;
pub mod media_cfg;
pub mod media_opt;
mod media_opt_ops;
pub mod notification;
pub mod op;
pub mod profile;
pub mod ptz;
pub mod ptz_nodes;
pub mod ptz_presets;
pub mod ptz_types;
pub mod scope;
pub mod soap;
pub mod svc_caps;
pub mod topic_set;
pub mod topics;
pub mod tree;
pub mod uri;
pub mod value;
pub mod writer;
pub mod wsd;
mod wsd_build;
pub mod wsd_device;
mod wsd_parse;
pub mod wsn;
pub mod wsse;
mod wsse_verify;
pub mod xml;

#[cfg(feature = "fuzzing")]
pub mod fuzzing;
#[cfg(feature = "fuzzing")]
mod fuzzing_wsd;
