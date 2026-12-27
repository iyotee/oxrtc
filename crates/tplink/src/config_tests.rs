use super::*;

#[test]
fn defaults_to_the_main_channel_at_full_resolution() {
    let config = SessionConfig::new("192.0.2.1", Brand::Tapo, "secret", "");
    assert_eq!(config.port, DEFAULT_PORT);
    assert_eq!(config.channel, 0);
    assert_eq!(config.subtype.as_str(), "HD");
    assert_eq!(config.timeout, Duration::from_secs(15));
    assert!(config.device_id.is_none());
}

#[test]
fn subtype_names_match_the_camera_s_resolutions() {
    assert_eq!(Subtype::Hd.as_str(), "HD");
    assert_eq!(Subtype::Vga.as_str(), "VGA");
}
