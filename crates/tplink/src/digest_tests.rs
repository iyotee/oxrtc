use super::*;

#[test]
fn hashes_the_cloud_password_with_the_challenge_s_chosen_algorithm() {
    // MD5("secret1") and SHA-256("secret1"), uppercase hex, each 32/64 chars.
    let md5 = tapo_cloud_password_hash("secret1", false);
    assert_eq!(md5.len(), 32);
    assert_eq!(md5, md5.to_uppercase());
    let sha256 = tapo_cloud_password_hash("secret1", true);
    assert_eq!(sha256.len(), 64);
    assert_eq!(sha256, sha256.to_uppercase());
    assert_ne!(md5, sha256);
}

#[test]
fn a_cloud_password_url_becomes_admin_and_its_hash() {
    let (user, pass) = auth_credentials(Brand::Tapo, "mycloudpw", "", false);
    assert_eq!(user, "admin");
    assert_eq!(pass, tapo_cloud_password_hash("mycloudpw", false));
}

#[test]
fn a_pre_hashed_tapo_url_is_passed_through() {
    let (user, pass) = auth_credentials(Brand::Tapo, "admin", "ALREADYHASHED", false);
    assert_eq!(user, "admin");
    assert_eq!(pass, "ALREADYHASHED");
}

#[test]
fn a_vigi_admin_password_is_encoded_for_the_digest_step_only() {
    let (user, pass) = auth_credentials(Brand::Vigi, "admin", "hunter2", false);
    assert_eq!(user, "admin");
    assert_eq!(pass, vigi_security_encode("hunter2"));
    assert_ne!(pass, "hunter2");
}

#[test]
fn the_key_exchange_step_never_encodes_a_vigi_password() {
    let (user, pass) = key_credentials(Brand::Vigi, "admin", "hunter2", false, None);
    assert_eq!(user, "admin");
    assert_eq!(pass, "hunter2");
}

#[test]
fn an_unprovisioned_camera_overrides_both_steps_of_the_key_exchange() {
    let (user, pass) = key_credentials(Brand::Tapo, "mycloudpw", "", false, Some("none"));
    assert_eq!(user, UNPROVISIONED_USERNAME);
    assert_eq!(pass, UNPROVISIONED_PASSWORD);
}

#[test]
fn vigi_encoding_is_stable_and_never_empty() {
    assert!(!vigi_security_encode("").is_empty());
    assert_eq!(vigi_security_encode("same"), vigi_security_encode("same"));
    assert_ne!(vigi_security_encode("a"), vigi_security_encode("b"));
}

#[test]
fn vigi_encoding_output_length_follows_the_longer_of_the_two_keys() {
    // Shorter than the 15-byte fixed key: output is still 15 bytes.
    assert_eq!(vigi_security_encode("ab").chars().count(), 15);
    // Longer than it: output follows the password.
    assert_eq!(vigi_security_encode("a".repeat(20).as_str()).chars().count(), 20);
}
