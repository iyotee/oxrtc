//! A transport packet's header and adaptation field (ISO/IEC 13818-1,
//! 2.4.3.2 and 2.4.3.4), read from exactly 188 bytes.

/// What the adaptation field says.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Adaptation {
    /// `discontinuity_indicator`.
    pub discontinuity: bool,
    /// `random_access_indicator`.
    pub random_access: bool,
    /// The program clock reference on the 27 MHz clock (base * 300 + extension).
    pub pcr: Option<u64>,
}

/// A packet read.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Header<'a> {
    pub pid: u16,
    /// `payload_unit_start_indicator`.
    pub start: bool,
    /// `transport_error_indicator`.
    pub error: bool,
    /// `transport_scrambling_control`.
    pub scrambling: u8,
    pub counter: u8,
    pub has_payload: bool,
    pub adaptation: Adaptation,
    pub payload: &'a [u8],
}

fn field(field: &[u8]) -> Adaptation {
    let Some((&flags, rest)) = field.split_first() else { return Adaptation::default() };
    let pcr = if flags & 0x10 != 0
        && let Some(&[a, b, c, d, e, f]) = rest.first_chunk::<6>()
    {
        let base = (u64::from(u32::from_be_bytes([a, b, c, d])) << 1) | u64::from(e >> 7);
        let extension = (u64::from(e & 1) << 8) | u64::from(f);
        Some(base * 300 + extension)
    } else {
        None
    };
    Adaptation { discontinuity: flags & 0x80 != 0, random_access: flags & 0x40 != 0, pcr }
}

/// The packet's header, or `None` for a packet that cannot be one: no sync
/// byte, the reserved adaptation control, an adaptation field that does not
/// fit.
pub(crate) fn parse(packet: &[u8]) -> Option<Header<'_>> {
    let [sync, b1, b2, b3, rest @ ..] = packet else { return None };
    if *sync != 0x47 {
        return None;
    }
    let control = (b3 >> 4) & 3;
    let (adaptation, payload) = match control {
        1 => (Adaptation::default(), rest),
        2 | 3 => {
            let (&length, after) = rest.split_first()?;
            let length = usize::from(length);
            let adaptation = field(after.get(..length)?);
            let payload = if control == 3 { after.get(length..)? } else { &[] };
            (adaptation, payload)
        }
        _ => return None,
    };
    Some(Header {
        pid: (u16::from(b1 & 0x1F) << 8) | u16::from(*b2),
        start: b1 & 0x40 != 0,
        error: b1 & 0x80 != 0,
        scrambling: b3 >> 6,
        counter: b3 & 0x0F,
        has_payload: control & 1 != 0,
        adaptation,
        payload,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(control: u8, field: &[u8]) -> Vec<u8> {
        let mut out = vec![0x47, 0x41, 0x00, (control << 4) | 5];
        if control & 2 != 0 {
            out.push(field.len() as u8);
            out.extend_from_slice(field);
        }
        out.resize(188, 0xAA);
        out
    }

    #[test]
    fn a_payload_only_packet() {
        let p = packet(1, &[]);
        let h = parse(&p).unwrap();
        assert_eq!((h.pid, h.start, h.counter, h.has_payload), (0x100, true, 5, true));
        assert_eq!(h.payload.len(), 184);
    }

    #[test]
    fn the_adaptation_field_is_read_pcr_included() {
        // PCR base 0x1_2345_6789, extension 0x155.
        let base: u64 = 0x1_2345_6789;
        let field = [
            0xD0,
            (base >> 25) as u8,
            (base >> 17) as u8,
            (base >> 9) as u8,
            (base >> 1) as u8,
            ((base & 1) as u8) << 7 | 0x7E | 1,
            0x55,
        ];
        let p = packet(3, &field);
        let h = parse(&p).unwrap();
        assert!(h.adaptation.discontinuity && h.adaptation.random_access);
        assert_eq!(h.adaptation.pcr, Some(base * 300 + 0x155));
        assert_eq!(h.payload.len(), 184 - 1 - field.len());
    }

    #[test]
    fn a_packet_that_cannot_be_read_is_none() {
        assert!(parse(&packet(0, &[])).is_none(), "reserved control");
        let mut p = packet(3, &[0x00]);
        p[4] = 200;
        assert!(parse(&p).is_none(), "a field past the packet");
        p[0] = 0x46;
        assert!(parse(&p).is_none(), "no sync");
        assert!(parse(&[0x47, 0, 0]).is_none());
    }

    #[test]
    fn an_adaptation_only_packet_has_no_payload() {
        let p = packet(2, &[0x10, 0, 0, 0, 0, 0, 0]);
        let h = parse(&p).unwrap();
        assert!(!h.has_payload && h.payload.is_empty());
    }
}
