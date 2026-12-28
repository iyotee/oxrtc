//! The ways a camera of Home Assistant is read live (the stream modes of a
//! `hass:` source): `webrtc` here (HASAPI3); the legacy protocol, the choice of
//! a mode and the HTTP modes are HASAPI4 and 5.

pub mod webrtc;
pub mod webrtc_wire;
