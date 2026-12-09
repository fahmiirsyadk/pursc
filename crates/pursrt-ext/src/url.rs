//! `Pursc.URL`: a URL parsed to a record, by the `url` crate, with the parts a WHATWG `URL` reports.
use super::*;
use ::url::{Host, Origin, Url};

/// The parts of a parsed URL, in the order the record is built: `href`, `protocol`, `username`, `password`, `host`,
/// `hostname`, `port`, `pathname`, `search`, `hash`, `origin`.
pub fn parts(u: &Url) -> [String; 11] {
    let hostname = match u.host() {
        Some(Host::Ipv6(ip)) => format!("[{ip}]"),
        Some(Host::Ipv4(ip)) => ip.to_string(),
        Some(Host::Domain(d)) => d.to_string(),
        None => String::new(),
    };
    let port = u.port().map(|p| p.to_string()).unwrap_or_default();
    let host = if port.is_empty() { hostname.clone() } else { format!("{hostname}:{port}") };
    let path = match u.path() {
        "" if u.host_str().is_some() => "/".to_string(),
        p => p.to_string(),
    };
    let query = u.query().map(|q| format!("?{q}")).unwrap_or_default();
    let fragment = u.fragment().map(|f| format!("#{f}")).unwrap_or_default();
    let origin = match u.origin() {
        Origin::Tuple(scheme, _, port) => {
            let auth = if port == default_port(&scheme) { hostname.clone() } else { format!("{hostname}:{port}") };
            format!("{scheme}://{auth}")
        }
        _ => "null".to_string(),
    };
    [u.as_str().to_string(), format!("{}:", u.scheme()), u.username().to_string(), u.password().unwrap_or("").to_string(), host, hostname, port, path, query, fragment, origin]
}

/// The port a scheme uses when none is written.
fn default_port(scheme: &str) -> u16 {
    match scheme {
        "http" | "ws" => 80,
        "https" | "wss" => 443,
        "ftp" => 21,
        _ => 0,
    }
}

/// `parseFx input base`: the record for `input`, resolved against `base` when `base` is not empty, or null.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_url_parse(input: u64, base: u64) -> u64 {
    let input = text(input);
    let base = text(base);
    let parsed = if base.is_empty() { Url::parse(&input) } else { Url::parse(&base).and_then(|b| b.join(&input)) };
    match parsed {
        Ok(u) => {
            let r = rt_alloc(REC, 22);
            let labels = [label::HREF, label::PROTOCOL, label::USERNAME, label::PASSWORD, label::HOST, label::HOSTNAME, label::PORT, label::PATHNAME, label::SEARCH, label::HASH, label::ORIGIN];
            for (i, (label, part)) in labels.iter().zip(parts(&u).iter()).enumerate() {
                *r.add(1 + 2 * i) = *label;
                *r.add(2 + 2 * i) = new_str(&[part.as_bytes()]);
            }
            r as u64
        }
        Err(_) => NULLISH,
    }
}
