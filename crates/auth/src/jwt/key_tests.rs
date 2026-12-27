use super::*;

const RSA: &str = include_str!("../../tests/fixtures/jwt/rsa2048.pem");
const RSA_PKCS1: &str = include_str!("../../tests/fixtures/jwt/rsa2048_pkcs1.pem");
const RSA_SMALL: &str = include_str!("../../tests/fixtures/jwt/rsa1024.pem");
const RSA_CERT: &str = include_str!("../../tests/fixtures/jwt/rsa2048_cert.pem");
const P256: &str = include_str!("../../tests/fixtures/jwt/p256.pem");
const P384: &str = include_str!("../../tests/fixtures/jwt/p384.pem");
const P521: &str = include_str!("../../tests/fixtures/jwt/p521.pem");
const P256_CERT: &str = include_str!("../../tests/fixtures/jwt/p256_cert.pem");
const ED: &str = include_str!("../../tests/fixtures/jwt/ed25519.pem");
const TWO: &str = include_str!("../../tests/fixtures/jwt/two_keys.pem");

fn only(text: &str) -> Key {
    let mut keys = Key::from_pem(text).expect("the fixture is a key");
    assert_eq!(keys.len(), 1);
    keys.remove(0)
}

#[test]
fn every_public_key_form_reads_to_its_family() {
    assert_eq!(only(RSA).family(), Family::Rsa);
    assert_eq!(only(RSA_PKCS1).family(), Family::Rsa);
    assert_eq!(only(RSA_CERT).family(), Family::Rsa);
    assert_eq!(only(P256).family(), Family::Ec(Curve::P256));
    assert_eq!(only(P256_CERT).family(), Family::Ec(Curve::P256));
    assert_eq!(only(P384).family(), Family::Ec(Curve::P384));
    assert_eq!(only(P521).family(), Family::Ec(Curve::P521));
    assert_eq!(only(ED).family(), Family::Ed25519);
}

#[test]
fn the_same_rsa_key_in_three_containers_is_the_same_key() {
    let (a, b, c) = (only(RSA), only(RSA_PKCS1), only(RSA_CERT));
    let bytes = |key: &Key| match key.material() {
        Material::Rsa(der) => der.clone(),
        _ => Vec::new(),
    };
    assert_eq!(bytes(&a), bytes(&b));
    assert_eq!(bytes(&a), bytes(&c));
}

#[test]
fn a_file_with_two_keys_gives_both_in_order() {
    let keys = Key::from_pem(TWO).unwrap();
    assert_eq!(keys.iter().map(Key::family).collect::<Vec<_>>(), [Family::Rsa, Family::Ec(Curve::P256)]);
}

#[test]
fn an_rsa_key_under_2048_bits_is_refused() {
    assert_eq!(Key::from_pem(RSA_SMALL).unwrap_err(), KeyError::RsaSize(1024));
    assert!(matches!(Key::from_rsa(&[0xff; 255], &[1, 0, 1]), Err(KeyError::RsaSize(2040))));
    assert!(Key::from_rsa(&[0xff; 256], &[1, 0, 1]).is_ok());
    assert!(matches!(Key::from_rsa(&[0xff; 1025], &[1, 0, 1]), Err(KeyError::RsaSize(8200))));
    assert_eq!(Key::from_rsa(&[0xff; 256], &[2]).unwrap_err(), KeyError::RsaExponent);
    assert_eq!(Key::from_rsa(&[0xff; 256], &[1]).unwrap_err(), KeyError::RsaExponent);
}

#[test]
fn a_secret_shorter_than_32_bytes_is_refused() {
    assert_eq!(Key::from_secret(&[b'k'; 31]).unwrap_err(), KeyError::SecretLength(31));
    assert!(Key::from_secret(&[b'k'; 32]).is_ok());
    assert_eq!(
        Key::from_secret(&vec![b'k'; MAX_SECRET_BYTES + 1]).unwrap_err(),
        KeyError::SecretLength(MAX_SECRET_BYTES + 1)
    );
}

#[test]
fn a_secret_never_prints() {
    let shown = format!("{:?}", Key::from_secret(b"0123456789abcdef0123456789abcdef").unwrap().with_kid("k1"));
    assert!(!shown.contains("0123456789"), "{shown}");
    assert!(shown.contains("Hmac") && shown.contains("k1"), "{shown}");
}

#[test]
fn a_private_key_is_refused_by_name() {
    let text = "-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----\n";
    assert_eq!(Key::from_pem(text).unwrap_err(), KeyError::PrivateKey);
    let text = "-----BEGIN RSA PRIVATE KEY-----\nAAAA\n-----END RSA PRIVATE KEY-----\n";
    assert_eq!(Key::from_pem(text).unwrap_err(), KeyError::PrivateKey);
    let text = "-----BEGIN EC PRIVATE KEY-----\nAAAA\n-----END EC PRIVATE KEY-----\n";
    assert_eq!(Key::from_pem(text).unwrap_err(), KeyError::PrivateKey);
}

#[test]
fn what_is_not_a_public_key_is_refused_without_quoting_it() {
    for text in [
        "",
        "not pem at all",
        "-----BEGIN PUBLIC KEY-----\nAAAA\n-----END PUBLIC KEY-----\n",
        "-----BEGIN X509 CRL-----\nAAAA\n-----END X509 CRL-----\n",
        "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n",
    ] {
        let error = Key::from_pem(text).unwrap_err().to_string();
        assert!(!error.contains("AAAA") && !error.contains("not pem at all"), "{error}");
    }
}

#[test]
fn an_ec_point_of_the_wrong_size_is_refused() {
    assert_eq!(Key::from_ec(Curve::P256, &[1; 31], &[1; 32]).unwrap_err(), KeyError::EcPoint(32));
    assert!(Key::from_ec(Curve::P521, &[1; 66], &[1; 66]).is_ok());
    assert_eq!(Key::from_ed25519(&[0; 31]).unwrap_err(), KeyError::Ed25519Length);
}

#[test]
fn an_ec_spki_with_a_foreign_curve_is_refused() {
    // secp256k1 (1.3.132.0.10) in a SubjectPublicKeyInfo of 65 point bytes
    let mut spki = vec![
        0x30, 0x56, 0x30, 0x10, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x05, 0x2b, 0x81, 0x04,
        0x00, 0x0a,
    ];
    spki.extend([0x03, 0x42, 0x00, 0x04]);
    spki.extend([1u8; 64]);
    let text = format!("-----BEGIN PUBLIC KEY-----\n{}\n-----END PUBLIC KEY-----\n", base64_std(&spki));
    assert!(matches!(Key::from_pem(&text), Err(KeyError::Unsupported(_))));
}

fn base64_std(bytes: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}
