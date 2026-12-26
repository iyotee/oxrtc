//! Authorization: what each route of the API needs (F20-AUTH, step H2).
//!
//! [`table`] is the data, one row per route; [`routes`] reads a request
//! against it. The action and protocol names are the contract's own
//! (`oxrtc_core::auth`, F20A1).

pub mod routes;
pub mod table;
