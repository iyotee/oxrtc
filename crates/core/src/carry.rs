//! The ratchet of F30 CDC2: every crate that dispatches on a [`Codec`] says, for
//! each codec of [`Codec::ALL`], whether it carries it, or why not.
//!
//! A crate keeps two small tables (the codecs its dispatch handles, and the
//! codecs it does not with the reason) and builds `carries(Codec) -> Carry`
//! from them with [`Carry::from_tables`]. One test per crate hands that
//! function to [`assert_every_codec_listed`], which fails naming the codec nobody
//! listed: a lane that adds a variant to [`Codec`] cannot forget a crate, and a
//! lane that carries a codec flips its row from the second table to the first
//! in the same commit. `docs/CODECS.md` (CDC3) is held to the same functions.

use crate::media::Codec;

/// What a crate does with a codec.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Carry {
    /// The crate handles it.
    Yes,
    /// The crate does not, for this reason (a sentence a reader of the matrix can use).
    No(&'static str),
}

/// The reason [`Carry::from_tables`] gives a codec that neither table lists.
pub const UNLISTED: &str = "unlisted";

impl Carry {
    /// Whether the crate handles the codec.
    pub fn is_yes(self) -> bool {
        matches!(self, Self::Yes)
    }

    /// The answer for `codec` from a crate's two tables: carried, unsupported
    /// with a reason, or [`UNLISTED`] (which the ratchet test refuses).
    pub fn from_tables(codec: Codec, carried: &[Codec], unsupported: &[(Codec, &'static str)]) -> Self {
        if carried.contains(&codec) {
            return Self::Yes;
        }
        unsupported.iter().find(|(c, _)| *c == codec).map_or(Self::No(UNLISTED), |(_, why)| Self::No(why))
    }
}

/// The ratchet: panics, naming the crate and the codec, when `carries` answers
/// [`UNLISTED`] or an empty reason for a codec of [`Codec::ALL`].
///
/// # Panics
///
/// By design: it is an assertion for tests.
pub fn assert_every_codec_listed(crate_name: &str, carries: impl Fn(Codec) -> Carry) {
    for codec in Codec::ALL {
        if let Carry::No(why) = carries(codec) {
            assert!(
                why != UNLISTED && !why.trim().is_empty(),
                "{crate_name}: {codec:?} is neither carried nor listed as unsupported with a reason"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_decide() {
        let carried = [Codec::H264];
        let unsupported = [(Codec::Vp8, "later")];
        assert_eq!(Carry::from_tables(Codec::H264, &carried, &unsupported), Carry::Yes);
        assert_eq!(Carry::from_tables(Codec::Vp8, &carried, &unsupported), Carry::No("later"));
        assert_eq!(Carry::from_tables(Codec::Vp9, &carried, &unsupported), Carry::No(UNLISTED));
    }

    #[test]
    #[should_panic(expected = "Vp9")]
    fn an_unlisted_codec_fails_by_name() {
        assert_every_codec_listed("test", |c| match c {
            Codec::Vp9 => Carry::No(UNLISTED),
            _ => Carry::Yes,
        });
    }

    #[test]
    #[should_panic(expected = "Av1")]
    fn an_empty_reason_fails_by_name() {
        assert_every_codec_listed("test", |c| if c == Codec::Av1 { Carry::No(" ") } else { Carry::Yes });
    }
}
