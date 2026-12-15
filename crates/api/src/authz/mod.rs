//! Authorization: what each route of the API needs (F20-AUTH, step H2).
//!
//! [`table`] is the data, one row per route; [`routes`] reads a request
//! against it; [`names`] holds the action and protocol names until the
//! contract of F20A1 lands in `oxrtc-core`.

pub mod names;
pub mod routes;
pub mod table;
