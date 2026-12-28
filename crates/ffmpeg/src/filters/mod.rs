//! Video filters built from checked parts instead of pasted into FFmpeg's
//! filter graph (F16-FFSRC): today `drawtext`, whose raw form can read a file
//! of the machine and continue the graph with another filter.

pub mod chain;
pub mod drawtext;
