#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use super::*;
use crate::writer::ns;
use crate::wsd::{AppSequence, Dialect, NS_DN, uuid_urn};
use crate::xml::QName;
use proptest::prelude::*;
use std::path::{Path, PathBuf};

fn seeds_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/wsd_message")
}

/// The datagrams whose text the seed files pin.
fn built_seeds() -> Vec<(&'static str, String)> {
    let t = Target {
        endpoint: "urn:uuid:2419d68a-2dd2-21b2-a205-c056e3aabbcc".into(),
        types: vec![QName::new(NS_DN, "NetworkVideoTransmitter"), QName::new(ns::TDS, "Device")],
        scopes: vec![
            "onvif://www.onvif.org/type/video_encoder".into(),
            "onvif://www.onvif.org/name/Front%20Door".into(),
            "onvif://www.onvif.org/hardware/IPC-1".into(),
            "onvif://www.onvif.org/Profile/S".into(),
        ],
        xaddrs: vec![
            "http://192.168.1.64/onvif/device_service".into(),
            "http://[fe80::1%25eth0]:80/onvif/device_service".into(),
        ],
        metadata_version: 7,
    };
    let seq = AppSequence { instance_id: 1_700_000_000, sequence_id: Some("urn:uuid:5".into()), message_number: 3 };
    let probe = Probe {
        types: vec![QName::new(NS_DN, "NetworkVideoTransmitter")],
        scopes: vec!["onvif://www.onvif.org/Profile".into(), "ldap:///o=Acme".into()],
        match_by: MatchRule::Ldap,
    };
    let mut out = Vec::new();
    for (tag, dialect) in [("v10", Dialect::V10), ("v11", Dialect::V11)] {
        let request = Datagram::probe(dialect, uuid_urn([1; 16]), probe.clone());
        let all = [
            ("probe", request.clone()),
            ("hello", Datagram::hello(dialect, uuid_urn([2; 16]), seq.clone(), t.clone())),
            ("bye", Datagram::bye(dialect, uuid_urn([3; 16]), seq.clone(), t.clone())),
            ("resolve", Datagram::resolve(dialect, uuid_urn([4; 16]), t.endpoint.clone())),
            (
                "probematches",
                Datagram::probe_matches(&request, uuid_urn([5; 16]), seq.clone(), vec![t.clone(), t.clone()]),
            ),
            ("resolvematches", Datagram::resolve_matches(&request, uuid_urn([6; 16]), seq.clone(), Some(t.clone()))),
        ];
        for (name, d) in all {
            let file: &'static str = Box::leak(format!("built_{tag}_{name}.xml").into_boxed_str());
            out.push((file, d.build()));
        }
    }
    out
}

#[test]
fn the_built_seed_files_are_the_current_output() {
    // OXRTC_WRITE_SEEDS=1 rewrites them after a deliberate change to the writer.
    let write = std::env::var_os("OXRTC_WRITE_SEEDS").is_some();
    for (name, text) in built_seeds() {
        let path = seeds_dir().join(name);
        if write {
            std::fs::create_dir_all(seeds_dir()).unwrap();
            std::fs::write(&path, &text).unwrap();
        }
        let on_disk = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        assert_eq!(on_disk.replace("\r\n", "\n"), text, "{name} is stale (OXRTC_WRITE_SEEDS=1 rewrites it)");
    }
}

#[test]
fn every_seed_file_passes_the_harness() {
    let mut count = 0;
    for entry in std::fs::read_dir(seeds_dir()).unwrap() {
        let path = entry.unwrap().path();
        let data = std::fs::read(&path).unwrap();
        wsd_message(&data).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        assert!(Datagram::parse(&data).is_ok(), "{} does not parse", path.display());
        count += 1;
    }
    assert!(count >= 14, "{count} seed files");
}

#[test]
fn mutated_seeds_never_break_the_harness() {
    // A deterministic stand-in for the fuzzer on structured input: each seed
    // cut, doubled, flipped or given a stray byte at pseudo-random places.
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    for entry in std::fs::read_dir(seeds_dir()).unwrap() {
        let seed = std::fs::read(entry.unwrap().path()).unwrap();
        for _ in 0..200 {
            let mut data = seed.clone();
            let at = usize::try_from(next()).unwrap() % data.len().max(1);
            match next() % 4 {
                0 => data.truncate(at),
                1 => data.splice(at..at, seed[at..].iter().copied().take(64)).for_each(drop),
                2 => data[at] ^= 1 << (next() % 8),
                _ => data.insert(at, [b'<', b'&', b'%', 0, b' '][usize::try_from(next() % 5).unwrap()]),
            }
            wsd_message(&data).unwrap_or_else(|e| panic!("{e}\n{}", String::from_utf8_lossy(&data)));
        }
    }
}

#[test]
fn empty_and_garbage_input_are_refused_quietly() {
    assert!(wsd_message(&[]).is_ok());
    assert!(wsd_message(b"\xff\xfe<").is_ok());
    assert!(wsd_message(b"<a/>").is_ok());
}

#[test]
fn the_harness_catches_an_item_over_the_bound() {
    let t = Target { xaddrs: vec!["http://h/".into(); MAX_XADDRS + 1], ..Target::default() };
    let d = Datagram::hello(
        Dialect::V10,
        uuid_urn([1; 16]),
        AppSequence { instance_id: 1, sequence_id: None, message_number: 1 },
        t,
    );
    assert!(check_bounds(&d).is_err());
}

fn arb_target() -> impl Strategy<Value = Target> {
    let pool = vec![
        QName::new(NS_DN, "NetworkVideoTransmitter"),
        QName::new(ns::TDS, "Device"),
        QName::new("urn:vendor:x", "Thing"),
        QName::local("Bare"),
    ];
    let types = proptest::sample::subsequence(pool, 0..=4);
    (
        "urn:uuid:[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}",
        types,
        proptest::collection::btree_set(
            "onvif://www\\.onvif\\.org/(name|hardware|type|Profile)/[A-Za-z0-9%._-]{1,20}",
            0..6,
        ),
        proptest::collection::btree_set(
            "https?://(10\\.0\\.0\\.[0-9]{1,3}|\\[fe80::[0-9a-f]{1,4}%25eth0\\])(:[0-9]{2,4})?/onvif/[a-z_]{1,12}",
            0..4,
        ),
        any::<u32>(),
    )
        .prop_map(|(endpoint, types, scopes, xaddrs, metadata_version)| Target {
            endpoint,
            types,
            scopes: scopes.into_iter().collect(),
            xaddrs: xaddrs.into_iter().collect(),
            metadata_version,
        })
}

proptest! {
    #[test]
    fn any_bytes_as_a_datagram_hold_the_harness(data: Vec<u8>) {
        prop_assert!(wsd_message(&data).is_ok());
    }

    #[test]
    fn any_text_as_two_scopes_never_panics(a in "\\PC{0,64}", b in "\\PC{0,64}") {
        for rule in [MatchRule::Rfc3986, MatchRule::Strcmp0, MatchRule::Uuid, MatchRule::Ldap, MatchRule::None] {
            let _ = scope_matches(&rule, &a, &b);
        }
    }

    #[test]
    fn build_then_parse_gives_back_what_was_built(
        t in arb_target(),
        v11: bool,
        v11_soap: bool,
        id: [u8; 16],
        instance: u32,
        number: u32,
        pick in 0usize..6,
    ) {
        let dialect = if v11 { Dialect::V11 } else { Dialect::V10 };
        let seq = AppSequence { instance_id: instance, sequence_id: None, message_number: number };
        let probe = Probe { types: t.types.clone(), scopes: t.scopes.clone(), match_by: MatchRule::Strcmp0 };
        let request = Datagram::probe(dialect, uuid_urn(id), probe);
        let mut built = match pick {
            0 => request.clone(),
            1 => Datagram::hello(dialect, uuid_urn(id), seq, t.clone()),
            2 => Datagram::bye(dialect, uuid_urn(id), seq, t.clone()),
            3 => Datagram::resolve(dialect, uuid_urn(id), t.endpoint.clone()),
            4 => Datagram::probe_matches(&request, uuid_urn(id), seq, vec![t.clone(), t.clone()]),
            _ => Datagram::resolve_matches(&request, uuid_urn(id), seq, Some(t.clone())),
        };
        if v11_soap {
            built.soap = crate::soap::Version::V11;
        }
        let text = built.build();
        let mut back = Datagram::parse(text.as_bytes()).map_err(|e| TestCaseError::fail(format!("{e}: {text}")))?;
        prop_assert_eq!(back.header.action.take(), Some(dialect.action(built.message.kind())));
        prop_assert_eq!(back, built);
    }
}
