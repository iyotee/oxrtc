//! AC-3 and E-AC-3: the syncframe, its `dac3` fields and `dec3` (MPG2, AUD5).
//!
//! Empty until the step that owns it lands: the three codec streams of F30 add
//! files to this crate, never lines to a shared one (CDC1). Its rules are the
//! crate's: total, bounded, honest.
