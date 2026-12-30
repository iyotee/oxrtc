use proptest::prelude::*;

use super::onvif_events;

const SEEDS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fuzz/seeds/onvif_events");

fn run(text: &[u8]) -> Result<(), String> {
    let mut data = vec![59];
    data.extend_from_slice(text);
    onvif_events(&data)
}

#[test]
fn every_seed_and_every_kept_message_passes() {
    let kept = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/oxrtc_built");
    let asked = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/zeep_onvif_zeep_async_4.3.0/requests");
    let mut seen = 0;
    for dir in [SEEDS, kept, asked] {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let text = std::fs::read(&path).unwrap();
            // A seed already starts with the byte that picks the depth.
            let checked = if dir == SEEDS { onvif_events(&text) } else { run(&text) };
            checked.unwrap_or_else(|e| panic!("{path:?}: {e}"));
            seen += 1;
        }
    }
    assert!(seen > 180, "{seen}");
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]

    #[test]
    fn any_bytes_pass(data in proptest::collection::vec(any::<u8>(), 0..400)) {
        prop_assert_eq!(onvif_events(&data), Ok(()));
    }

    #[test]
    fn durations_and_times_near_valid_pass(text in "P[0-9YMWDTHS.]{0,20}|[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9:.Z+-]{0,14}") {
        prop_assert_eq!(run(text.as_bytes()), Ok(()));
    }

    #[test]
    fn notifications_of_any_text_round_trip(
        topic in "[a-z0-9:/. ]{0,40}|tns1:[A-Za-z/]{0,300}",
        name in "\\PC{0,12}",
        value in "\\PC{0,12}",
    ) {
        let n = crate::notification::Notification {
            topic,
            source: vec![(name.clone(), value.clone())],
            data: vec![(name, value)],
            ..Default::default()
        };
        let text = crate::op::request_envelope::<crate::wsn::Notify>(crate::soap::Version::V12, &vec![n]);
        prop_assert_eq!(run(text.as_bytes()), Ok(()));
    }
}
