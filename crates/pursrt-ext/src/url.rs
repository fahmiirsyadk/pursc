//! `Pursc.URL`: a URL parsed to a record, by the `url` crate, with the parts a WHATWG `URL` reports.
use super::*;
use ::url::{quirks, Url};

/// `parseFx input base`: the record for `input`, resolved against `base` when `base` is not empty, or null.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_url_parse(input: u64, base: u64) -> u64 {
    let input = text(input);
    let base = text(base);
    let parsed = if base.is_empty() { Url::parse(&input) } else { Url::parse(&base).and_then(|b| b.join(&input)) };
    let Ok(u) = parsed else { return NULLISH };
    let origin = quirks::origin(&u);
    let parts = [
        (label::HREF, quirks::href(&u)),
        (label::PROTOCOL, quirks::protocol(&u)),
        (label::USERNAME, quirks::username(&u)),
        (label::PASSWORD, quirks::password(&u)),
        (label::HOST, quirks::host(&u)),
        (label::HOSTNAME, quirks::hostname(&u)),
        (label::PORT, quirks::port(&u)),
        (label::PATHNAME, quirks::pathname(&u)),
        (label::SEARCH, quirks::search(&u)),
        (label::HASH, quirks::hash(&u)),
        (label::ORIGIN, &origin),
    ];
    let r = rt_alloc(REC, 2 * parts.len() as u64);
    for (i, (label, part)) in parts.iter().enumerate() {
        *r.add(1 + 2 * i) = *label;
        *r.add(2 + 2 * i) = new_str(&[part.as_bytes()]);
    }
    r as u64
}
