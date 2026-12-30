//! The RTMP listener (`rtmp.listen`, SRV3): built from the file, run beside the
//! others, stopped with them.

use std::time::Duration;

use oxrtc_api::config::{Config, MAX_MESSAGE_MIB};
use oxrtc_core::CancellationToken;
use oxrtc_rtmp::{RtmpServer, RtmpServerConfig};
use tokio_util::task::TaskTracker;

use crate::app::StartError;
use crate::listen;

/// `config`'s listener settings, each key over its default; `None` when
/// `rtmp.listen` is empty.
fn settings(config: &Config) -> Result<Option<RtmpServerConfig>, String> {
    let section = &config.rtmp;
    if section.listen.is_empty() {
        return Ok(None);
    }
    let defaults = RtmpServerConfig::default();
    let seconds = |configured: Option<usize>, default| configured.map_or(default, |s| Duration::from_secs(s as u64));
    let mib = |m: usize| m.saturating_mul(1024 * 1024);
    // A frame of `api.max_frame_mib` and its tag header; a message's length is
    // 24 bits, so 16 MiB less a byte at most.
    let max_message = section
        .max_message_mib
        .or(config.api.streams.max_frame_mib.map(|m| m.min(MAX_MESSAGE_MIB)))
        .map_or(defaults.max_message, |m| mib(m).saturating_add(1024).min(0x00ff_ffff));
    Ok(Some(RtmpServerConfig {
        listen: listen::parse("rtmp.listen", &section.listen)?,
        max_connections: section.max_connections.unwrap_or(defaults.max_connections),
        max_connections_per_ip: section.max_connections_per_ip.unwrap_or(defaults.max_connections_per_ip),
        handshake_timeout: seconds(section.handshake_timeout_seconds, defaults.handshake_timeout),
        read_timeout: seconds(section.read_timeout_seconds, defaults.read_timeout),
        write_timeout: seconds(section.write_timeout_seconds, defaults.write_timeout),
        max_message,
        queue_max_bytes: section.queue.max_mib.map(mib),
        queue_max_age: section.queue.max_seconds.map(|s| Duration::from_secs(s as u64)),
        create_streams: section.create_streams,
        override_publisher: section.override_publisher,
    }))
}

/// Binds the listener, when the file asks for one.
pub(crate) async fn bind(config: &Config) -> Result<Option<RtmpServer>, StartError> {
    let Some(settings) = settings(config).map_err(StartError::Config)? else {
        return Ok(None);
    };
    let listen = settings.listen;
    RtmpServer::bind(settings).await.map(Some).map_err(crate::app::bind_error("rtmp.listen", listen))
}

/// Runs it until `cancel` fires.
pub(crate) fn serve(server: RtmpServer, cancel: CancellationToken, tasks: &TaskTracker) {
    tracing::info!(addr = %server.local_addr(), "rtmp: listen");
    tasks.spawn(oxrtc_core::tasks::track("listener", "rtmp", server.run(cancel)));
}

#[cfg(test)]
mod tests {
    use oxrtc_api::config::parse;

    use super::*;

    fn settings_of(text: &str) -> Option<RtmpServerConfig> {
        settings(&parse(text).unwrap().0).unwrap()
    }

    #[test]
    fn no_address_is_no_listener() {
        assert!(settings_of("").is_none());
        assert!(settings_of("rtmp: {max_connections: 3}\n").is_none());
    }

    #[test]
    fn each_key_is_set_over_its_default() {
        let plain = settings_of("rtmp: {listen: '127.0.0.1:0'}\n").unwrap();
        assert_eq!((plain.max_connections, plain.max_connections_per_ip), (256, 128));
        assert_eq!(plain.max_message, 8 * 1024 * 1024 + 1024);
        assert!(plain.override_publisher && !plain.create_streams);

        let set = settings_of(
            "rtmp: {listen: ':0', max_connections: 3, max_connections_per_ip: 2, handshake_timeout_seconds: 4, \
             read_timeout_seconds: 5, write_timeout_seconds: 6, max_message_mib: 16, queue_max_mib: 1, \
             queue_max_seconds: 2, create_streams: true, override_publisher: false}\n",
        )
        .unwrap();
        assert_eq!((set.max_connections, set.max_connections_per_ip), (3, 2));
        assert_eq!(
            (set.handshake_timeout, set.read_timeout, set.write_timeout),
            (Duration::from_secs(4), Duration::from_secs(5), Duration::from_secs(6))
        );
        assert_eq!(set.max_message, 0x00ff_ffff);
        assert_eq!((set.queue_max_bytes, set.queue_max_age), (Some(1 << 20), Some(Duration::from_secs(2))));
        assert!(set.create_streams && !set.override_publisher);

        let framed = settings_of("api: {max_frame_mib: 2}\nrtmp: {listen: ':0'}\n").unwrap();
        assert_eq!(framed.max_message, 2 * 1024 * 1024 + 1024);
    }

    #[test]
    fn an_address_that_is_none_names_its_key() {
        let error = settings(&parse("rtmp: {listen: nowhere}\n").unwrap().0).unwrap_err();
        assert!(error.starts_with("rtmp.listen"), "{error}");
    }
}
