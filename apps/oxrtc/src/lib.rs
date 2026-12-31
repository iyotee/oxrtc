//! The oxrtc binary's parts, as a library so that tests can start a server
//! in-process: the command line, the go2rtc-shaped logger, the wiring of
//! every protocol crate around one [`oxrtc_core::Hub`], and the glue traits.
//!
//! `main` does only this: parse the command line, install the logger, load
//! the configuration, [`App::start`], wait for a signal, [`App::shutdown`].
#![forbid(unsafe_code)]

pub mod app;
pub mod auth_transport;
pub mod backends;
pub mod backends_publish;
pub mod backends_talk;
pub mod check;
pub mod cli;
pub mod cli_auth;
mod cli_auth_backend;
pub mod cli_auth_check;
pub mod cli_service;
pub mod clock;
pub mod confine;
pub mod daemon;
mod diag;
pub mod ffmpeg_probes;
pub mod gap;
pub mod hass;
mod ingest;
pub mod listen;
pub mod logging;
mod memory;
mod observe;
pub mod onvif;
mod onvif_device;
pub mod paths;
mod paths_live;
pub mod playback_backend;
pub mod record;
mod recordings;
pub mod reload;
mod rtmp;
#[cfg(windows)]
pub mod service;
pub mod speech;
pub mod supervisor;

pub use app::{Addresses, App, Launch, SHUTDOWN_DEADLINE, StartError, VERSION};
