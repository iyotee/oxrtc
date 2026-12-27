//! The camera integrations whose stream address is computed at run time.
//!
//! Each row was read in Home Assistant 2026.11.3 (`components/<domain>/camera.py`,
//! the line of its `stream_source`): the address comes from the device's own
//! answer, from a cloud account or from a coordinator's last poll, never from
//! what the config entry stores. So the files cannot name it, and the live API
//! of Home Assistant (a `hass.url` and a token) answers for these. A domain
//! that is not listed here is not a camera integration of 2026.11.3 with a
//! `stream_source`.

/// Why the files cannot name the address of these.
pub(super) const REASON: &str = "its stream address is computed at run time by the integration";

/// A camera integration; the line of its `camera.py` where `stream_source`
/// is defined is written after each row.
pub(super) struct LiveDomain {
    /// The integration's domain.
    pub domain: &'static str,
}

/// The table, sorted by domain (a test holds it to that).
pub(super) const LIVE_DOMAINS: &[LiveDomain] = &[
    LiveDomain { domain: "amcrest" },           // camera.py:262
    LiveDomain { domain: "android_ip_webcam" }, // camera.py:55
    LiveDomain { domain: "axis" },              // camera.py:150
    LiveDomain { domain: "doorbird" },          // camera.py:98
    LiveDomain { domain: "ezviz" },             // camera.py:181
    LiveDomain { domain: "freebox" },           // camera.py:110
    LiveDomain { domain: "hikvision" },         // camera.py:85
    LiveDomain { domain: "imou" },              // camera.py:93
    LiveDomain { domain: "nest" },              // camera.py:196
    LiveDomain { domain: "netatmo" },           // camera.py:236
    LiveDomain { domain: "onvif" },             // camera.py:76
    LiveDomain { domain: "qvr_pro" },           // camera.py:114
    LiveDomain { domain: "reolink" },           // camera.py:174
    LiveDomain { domain: "shelly" },            // camera.py:126
    LiveDomain { domain: "synology_dsm" },      // camera.py:187
    LiveDomain { domain: "tplink" },            // camera.py:141
    LiveDomain { domain: "tuya" },              // camera.py:106
    LiveDomain { domain: "unifiprotect" },      // camera.py:458
    LiveDomain { domain: "uvc" },               // camera.py:240
    LiveDomain { domain: "vivotek" },           // camera.py:144
];

/// Whether `domain` is one of them.
pub(super) fn is_live(domain: &str) -> bool {
    LIVE_DOMAINS.iter().any(|row| row.domain == domain)
}
