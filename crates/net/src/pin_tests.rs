// Test code: a failed expectation is a panic by design.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use super::*;

fn verifier(pin: [u8; 32]) -> Pinned {
    Pinned::new(pin, Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
}

fn verify(verifier: &Pinned, der: &[u8]) -> Result<ServerCertVerified, rustls::Error> {
    let name = ServerName::try_from("any.example").unwrap();
    verifier.verify_server_cert(&CertificateDer::from(der.to_vec()), &[], &name, &[], UnixTime::now())
}

#[test]
fn the_digest_is_sha256_of_the_der() {
    // SHA-256("abc"), FIPS 180-2 appendix B.1.
    assert_eq!(
        written(&digest(b"abc").unwrap()),
        "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(
        written(&digest(b"").unwrap()),
        "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
}

#[test]
fn only_the_pinned_certificate_goes_through_and_the_one_seen_is_kept() {
    let pinned = verifier(digest(b"the camera").unwrap());
    assert_eq!(pinned.seen(), None);
    assert!(verify(&pinned, b"the camera").is_ok());
    assert_eq!(pinned.seen(), digest(b"the camera"));
    // Whatever it is: another certificate, an empty one, one a parser would refuse.
    for other in [&b"another camera"[..], b"", b"the camera ", &[0x30, 0x03, 0x01][..]] {
        let error = verify(&pinned, other).unwrap_err();
        assert!(
            matches!(error, rustls::Error::InvalidCertificate(CertificateError::ApplicationVerificationFailure)),
            "{error}"
        );
        assert_eq!(pinned.seen(), digest(other));
    }
    assert!(verify(&pinned, b"the camera").is_ok(), "a refusal leaves no mark on the next attempt");
}

#[test]
fn the_signature_schemes_are_the_provider_s() {
    let provider = rustls::crypto::aws_lc_rs::default_provider();
    assert_eq!(
        verifier([0; 32]).supported_verify_schemes(),
        provider.signature_verification_algorithms.supported_schemes()
    );
}
