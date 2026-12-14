use super::*;

#[derive(Default)]
struct BitWriter(Vec<bool>);
impl BitWriter {
    fn put(&mut self, value: u32, n: u32) {
        for i in (0..n).rev() {
            self.0.push((value >> i) & 1 == 1);
        }
    }
    fn bytes(&self) -> Vec<u8> {
        self.0.chunks(8).map(|c| c.iter().enumerate().fold(0u8, |a, (i, b)| a | (u8::from(*b) << (7 - i)))).collect()
    }
}

/// VOS (simple profile L1), visual object, VOL 352x288 at 25.
fn stream() -> Vec<u8> {
    stream_with(25)
}

fn stream_with(resolution: u32) -> Vec<u8> {
    let mut bits = BitWriter::default();
    bits.put(0, 1); // random_accessible
    bits.put(1, 8); // simple
    bits.put(0, 1); // no identifier
    bits.put(1, 4); // aspect 1:1
    bits.put(0, 1); // vol_control_parameters
    bits.put(0, 2); // rectangular
    bits.put(1, 1);
    bits.put(resolution, 16);
    bits.put(1, 1);
    bits.put(1, 1); // fixed rate
    bits.put(1, 5); // increment, 5 bits for 25
    bits.put(1, 1);
    bits.put(352, 13);
    bits.put(1, 1);
    bits.put(288, 13);
    bits.put(1, 1);
    bits.put(0, 1); // progressive
    bits.put(1, 1); // obmc_disable
    bits.put(0, 1); // no sprite
    bits.put(0, 1); // 8 bit
    bits.put(0, 1); // quant type 0
    bits.put(0xFF, 8);
    let mut out = vec![0, 0, 1, VOS, 0x01, 0, 0, 1, VISUAL_OBJECT, 0x09, 0, 0, 1, 0x00, 0, 0, 1, 0x20];
    out.extend(bits.bytes());
    out
}

#[test]
fn reads_the_layer_and_dates_vops() {
    let mut data = stream();
    let config = parse_config(&data).expect("config");
    assert_eq!((config.vol.width, config.vol.height), (352, 288));
    assert_eq!(config.vol.time_resolution, 25);
    assert_eq!(config.vol.fixed_rate(), Some((25, 1)));
    assert_eq!(config.profile_level, Some(1));
    assert_eq!(config.codec_string().as_deref(), Some("mp4v.20.1"));
    assert_eq!(config.bytes.len(), data.len());
    assert!(config.params().is_ok());
    // Coded order I at tick 0, P at tick 3, B at tick 1.
    for (kind, inc) in [(0u32, 0u32), (1, 3), (2, 1)] {
        let mut bits = BitWriter::default();
        bits.put(kind, 2);
        bits.put(0, 1); // modulo_time_base
        bits.put(1, 1);
        bits.put(inc, 5);
        bits.put(1, 1);
        bits.put(1, 1); // coded
        bits.put(0xFF, 8);
        data.extend_from_slice(&[0, 0, 1, VOP]);
        data.extend(bits.bytes());
    }
    let found = scan_vops(&data, &config.vol);
    assert_eq!(found.len(), 3);
    let mut timeline = Timeline::default();
    let times: Vec<u64> = found.iter().map(|f| timeline.date(&config.vol, &f.vop)).collect();
    assert_eq!(times, vec![0, 3, 1]);
    assert!(found[0].vop.is_key() && !found[1].vop.is_key() && found[2].vop.kind == VopType::B);
    // The configuration stops where the first VOP begins.
    assert_eq!(parse_config(&data).map(|c| c.bytes.len()), Some(config.bytes.len()));
}

#[test]
fn a_second_wraps_the_time_base() {
    let vol = parse_config(&stream()).expect("config").vol;
    let mut timeline = Timeline::default();
    let p = |modulo, inc| Vop { kind: VopType::P, modulo_time_base: modulo, time_increment: inc, coded: true };
    let b = Vop { kind: VopType::B, modulo_time_base: 0, time_increment: 23, coded: true };
    assert_eq!(timeline.date(&vol, &p(0, 0)), 0);
    assert_eq!(timeline.date(&vol, &p(1, 3)), 28); // second 1, tick 3
    assert_eq!(timeline.date(&vol, &b), 23); // between them, from the previous base
}

#[test]
fn refuses_a_zero_resolution_and_cut_headers() {
    let good = stream();
    let zero = stream_with(0);
    assert!(parse_config(&zero).is_none());
    for cut in 0..good.len() {
        let _ = parse_config(good.get(..cut).unwrap_or(&[]));
    }
    let vol = parse_config(&good).expect("config").vol;
    assert!(parse_vop(&[0, 0, 1, VOP], &vol).is_none());
    assert!(parse_vop(&[0, 0, 1, VOP, 0xFF, 0xFF, 0xFF, 0xFF], &vol).is_none(), "an endless modulo run");
}

#[test]
fn a_gov_sets_the_seconds_the_next_vops_count_from() {
    let vol = parse_config(&stream()).expect("config").vol;
    let mut data = vec![0, 0, 1, GOV];
    // time_code: 0 h, 1 min, marker, 5 s; closed_gov 1, broken_link 0; padded.
    let mut bits = BitWriter::default();
    bits.put(0, 5);
    bits.put(1, 6);
    bits.put(1, 1);
    bits.put(5, 6);
    bits.put(1, 1);
    bits.put(0, 1);
    data.extend(bits.bytes());
    let gov = parse_gov(&data).expect("gov");
    assert_eq!(gov, Gov { seconds: 65, closed: true, broken_link: false });
    let mut timeline = Timeline::default();
    timeline.sync(&gov);
    let vop = Vop { kind: VopType::I, modulo_time_base: 0, time_increment: 2, coded: true };
    assert_eq!(timeline.date(&vol, &vop), 65 * 25 + 2);
    assert!(parse_gov(&data[..5]).is_none());
}
