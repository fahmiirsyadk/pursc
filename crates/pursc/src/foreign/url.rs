//! `Pursc.URL` (pursrt-ext's url.rs): a URL parsed into a record whose labels the registry numbers.
use super::{rt, Foreign};

pub const EXT: &[Foreign] = &[rt("Pursc.URL.parseFx", "rt_url_parse", 2)];
