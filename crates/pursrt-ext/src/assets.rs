//! `Pursc.HTTP.Static`: files under a directory, read from disk, or from the copy `pursc build --embed <dir>`
//! linked into the program when the directory is that one. Each answer carries an ETag, revalidated with 304; a
//! compressible file is served gzipped to a client that asks for it, with its own ETag.
use super::*;
use crate::http::{percent_decode, reply_whole, Headers, Out};
use std::borrow::Cow;
use std::collections::HashMap;
use std::io::Write;
use std::sync::OnceLock;
use std::time::UNIX_EPOCH;

/// A file the server can answer with: its bytes, a gzip copy if there is one, and the tag that identifies them.
struct File {
    raw: Cow<'static, [u8]>,
    gz: Option<Cow<'static, [u8]>>,
    /// The ETag body, without quotes: `<hex length>-<hex hash>` for an embedded file, `<hex length>-<hex mtime>`
    /// for one on disk.
    tag: String,
}

impl File {
    /// The gzip copy, made now for a compressible file on disk that has none beside it.
    fn gzipped(&mut self) -> Option<&[u8]> {
        if self.gz.is_none() {
            self.gz = compress(&self.raw).map(Cow::Owned);
        }
        self.gz.as_deref()
    }
}

struct Embedded {
    root: &'static str,
    files: HashMap<&'static str, (&'static [u8], Option<&'static [u8]>, String)>,
}

/// The `pursc_embed` data the compiler links in: `[u64 size][u32 n][root]` then `[u32 n][path][u64 n][bytes][u64 n]
/// [gzip bytes]` per file.
fn embedded() -> Option<&'static Embedded> {
    static EMBEDDED: OnceLock<Option<Embedded>> = OnceLock::new();
    EMBEDDED.get_or_init(|| {
        #[cfg(not(test))]
        let blob: &'static [u8] = unsafe {
            extern "C" { static pursc_embed: [u8; 8]; }
            let p = (&raw const pursc_embed).cast::<u8>();
            std::slice::from_raw_parts(p.add(8), u64::from_le_bytes(pursc_embed) as usize)
        };
        #[cfg(test)]
        let blob: &'static [u8] = &[];
        let mut rest = blob;
        let root = std::str::from_utf8(read(&mut rest, 4)?).ok()?;
        let mut files = HashMap::new();
        while let Some(name) = read(&mut rest, 4) {
            let bytes = read(&mut rest, 8)?;
            let gz = read(&mut rest, 8)?;
            let gz = (!gz.is_empty()).then_some(gz);
            let hash = bytes.iter().fold(0xcbf29ce484222325u64, |h, &b| (h ^ b as u64).wrapping_mul(0x100000001b3));
            files.insert(std::str::from_utf8(name).ok()?, (bytes, gz, format!("{:x}-{hash:x}", bytes.len())));
        }
        Some(Embedded { root, files })
    }).as_ref()
}

/// Reads a `[len]`-byte little-endian length from `rest`, then that many bytes of `rest`.
fn read<'a>(rest: &mut &'a [u8], len: usize) -> Option<&'a [u8]> {
    let n = (*rest).split_at_checked(len)?.0.iter().rev().fold(0usize, |a, &b| a << 8 | b as usize);
    let (value, tail) = (*rest).split_at_checked(len + n)?;
    *rest = tail;
    Some(&value[len..])
}

/// The file `rel` under `root`, from the embedded copy of `root` when there is one.
fn file(root: &str, rel: &str) -> Option<File> {
    if let Some(e) = embedded().filter(|e| e.root == root) {
        return e.files.get(rel).map(|(raw, gz, tag)| File { raw: Cow::Borrowed(raw), gz: gz.map(Cow::Borrowed), tag: tag.clone() });
    }
    let path = std::path::Path::new(root).join(rel);
    let meta = std::fs::metadata(&path).ok().filter(|m| m.is_file())?;
    let time = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_nanos();
    let raw = std::fs::read(&path).ok()?;
    let gz = std::fs::read(path.with_extension(format!("{}.gz", path.extension().map_or("".into(), |e| e.to_string_lossy())))).ok().map(Cow::Owned);
    Some(File { raw: Cow::Owned(raw), gz, tag: format!("{:x}-{time:x}", meta.len()) })
}

/// The gzip copy of a compressible file, made on the fly for one on disk: small enough to be worth the work, and
/// smaller than the original.
fn compress(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.len() < 256 || bytes.len() > 10 << 20 { return None }
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gz.write_all(bytes).ok()?;
    gz.finish().ok().filter(|g| g.len() < bytes.len())
}

/// Whether a file name carries a content hash (`app-3f9a1c2b.js`, `chunk.8d2e4f61a0.css`): a last stem segment of
/// 8 or more letters, digits and `_` with a digit in it. Such a file never changes, so browsers may cache it for good.
fn hashed(name: &str) -> bool {
    let stem = name.rsplit('/').next().and_then(|f| f.rsplit_once('.')).map_or("", |(s, _)| s);
    let h = stem.rsplit(['-', '.']).next().unwrap_or("");
    h.len() >= 8 && h.len() < stem.len() && h.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') && h.bytes().any(|b| b.is_ascii_digit())
}

/// Whether an `Accept-Encoding` value asks for gzip, and does not refuse it with `q=0`.
fn accepts_gzip(accept_encoding: &str) -> bool {
    accept_encoding.split(',').any(|coding| {
        let mut parts = coding.split(';');
        let token = parts.next().unwrap_or("").trim();
        let q = parts.find_map(|p| p.trim().strip_prefix("q=").and_then(|q| q.parse::<f32>().ok())).unwrap_or(1.0);
        token.eq_ignore_ascii_case("gzip") && q > 0.0
    })
}

/// The answer for `path`: the file, `<dir>/index.html` for a directory, and with `spa` the root's `index.html` for
/// a path whose last segment has no extension. `None` for no file, or a path that would leave `root`.
fn answer(root: &str, path: &str, if_none_match: &str, accept_encoding: &str, spa: bool, is_head: bool, extra: &[(Vec<u8>, Vec<u8>)]) -> Option<Out> {
    let rel = percent_decode(path.trim_start_matches('/').as_bytes())?;
    if rel.starts_with('/') || rel.contains(['\\', '\0']) || rel.split('/').any(|s| s == "..") { return None }
    let root = root.trim_start_matches("./").trim_end_matches('/');
    let dir_index = if rel.is_empty() || rel.ends_with('/') { format!("{rel}index.html") } else { format!("{rel}/index.html") };
    let route = spa && !rel.rsplit('/').next().unwrap_or("").contains('.');
    let (name, mut f) = [rel.as_str(), &dir_index, if route { "index.html" } else { "" }]
        .into_iter()
        .filter(|n| !n.is_empty())
        .find_map(|n| file(root, n).map(|f| (n.to_string(), f)))?;
    let compressible = crate::mime::compressible(&name);
    let gz = if compressible && accepts_gzip(accept_encoding) { f.gzipped().map(|b| b.to_vec()) } else { None };
    let (tag, encoding, len) = match &gz {
        Some(b) => (format!("\"{}-gz\"", f.tag), Some(b"gzip".as_slice()), b.len()),
        None => (format!("\"{}\"", f.tag), None, f.raw.len()),
    };
    let cache: &[u8] = if hashed(&name) { b"public, max-age=31536000, immutable" } else { b"no-cache" };
    let mut headers = vec![(b"etag".to_vec(), tag.clone().into_bytes()), (b"cache-control".to_vec(), cache.to_vec())];
    if compressible { headers.push((b"vary".to_vec(), b"accept-encoding".to_vec())) }
    if if_none_match.split(',').any(|t| t.trim() == tag) { return Some(with_extra(304, headers, vec![], extra)) }
    headers.push((b"content-type".to_vec(), crate::mime::content_type(&name).as_bytes().to_vec()));
    if let Some(encoding) = encoding { headers.push((b"content-encoding".to_vec(), encoding.to_vec())) }
    let body = if is_head {
        headers.push((b"content-length".to_vec(), len.to_string().into_bytes()));
        vec![]
    } else {
        gz.unwrap_or_else(|| f.raw.to_vec())
    };
    Some(with_extra(200, headers, body, extra))
}

/// `out` with `extra` headers added, one that shares a name replacing the header it has, so a caller can set its own
/// `cache-control` or `content-security-policy` without a duplicate.
fn with_extra(status: u16, mut headers: Headers, body: Vec<u8>, extra: &[(Vec<u8>, Vec<u8>)]) -> Out {
    for (name, value) in extra {
        match headers.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case(name)) {
            Some(header) => header.1 = value.clone(),
            None => headers.push((name.clone(), value.clone())),
        }
    }
    (status, headers, body)
}

/// `serveFileFx reply root path ifNoneMatch acceptEncoding spa isHead extraHeaders`: answers `reply` and gives
/// `true`, or `false` with no file. `extraHeaders` is a flat `[name, value, ...]` list.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_serve_file(r: u64, root: u64, path: u64, inm: u64, ae: u64, spa: u64, head: u64, extra: u64) -> u64 {
    effect(serve_file_code, &[r, root, path, inm, ae, spa, head, extra])
}

extern "C-unwind" fn serve_file_code(f: u64, _: u64) -> u64 {
    unsafe {
        let extra = elems(cap(f, 7)).iter().map(|&s| text(s).into_bytes()).collect::<Vec<_>>();
        let pairs = extra.chunks_exact(2).map(|p| (p[0].clone(), p[1].clone())).collect::<Vec<_>>();
        let out = answer(&text(cap(f, 1)), &text(cap(f, 2)), &text(cap(f, 3)), &text(cap(f, 4)), cap(f, 5) == TRUE, cap(f, 6) == TRUE, &pairs);
        match out {
            Some(out) => {
                reply_whole(cap(f, 0), out);
                TRUE
            }
            None => FALSE,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{answer, accepts_gzip, hashed};

    fn header(out: &super::Out, name: &str) -> Option<String> {
        out.1.iter().find(|(k, _)| k.eq_ignore_ascii_case(name.as_bytes())).map(|(_, v)| String::from_utf8(v.clone()).unwrap())
    }

    #[test]
    fn serves_files_index_pages_and_spa_routes_inside_root() {
        let root = std::env::temp_dir().join(format!("pursc-assets-{}", std::process::id()));
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::write(root.join("index.html"), "home").unwrap();
        std::fs::write(root.join("docs/index.html"), "docs").unwrap();
        std::fs::write(root.join("app.js"), "js").unwrap();
        let r = root.to_str().unwrap();
        let get = |p: &str, spa| answer(r, p, "", "", spa, false, &[]).map(|out| (out.0, String::from_utf8_lossy(&out.2).into_owned(), out));
        let (s, body, out) = get("/app.js", false).unwrap();
        assert_eq!((s, body.as_str()), (200, "js"));
        assert_eq!(header(&out, "content-type").as_deref(), Some("text/javascript"));
        let tag = header(&out, "etag").unwrap();
        assert_eq!(answer(r, "/app.js", &tag, "", false, false, &[]).unwrap().0, 304);
        assert_eq!(get("/", false).unwrap().1, "home");
        assert_eq!(get("/docs", false).unwrap().1, "docs");
        assert_eq!(get("/users/7", true).unwrap().1, "home");
        assert!(get("/users/7", false).is_none());
        assert!(get("/missing.png", true).is_none());
        assert!(get("/../etc/passwd", false).is_none());
        assert!(get("/%2E%2E/etc/passwd", false).is_none());
        assert!(get("/%2Fetc/passwd", false).is_none());
        assert!(hashed("assets/app-3f9a1c2b.js") && hashed("chunk.8d2e4f61a0.css"));
        assert!(!hashed("app.js") && !hashed("12345678.js") && !hashed("my-component.js") && !hashed("index.html"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn compresses_text_for_a_client_that_asks_and_tags_it_separately() {
        let root = std::env::temp_dir().join(format!("pursc-assets-gz-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let text = "the same words, over and over. ".repeat(64);
        std::fs::write(root.join("notes.txt"), &text).unwrap();
        std::fs::write(root.join("logo.png"), vec![0u8; 4096]).unwrap();
        let r = root.to_str().unwrap();
        let get = |p: &str, ae: &str| answer(r, p, "", ae, false, false, &[]).unwrap();
        let plain = get("/notes.txt", "");
        let gz = get("/notes.txt", "br, gzip;q=0.8");
        assert_eq!((plain.2.len(), String::from_utf8(plain.2.clone()).unwrap()), (text.len(), text.clone()));
        assert!(gz.2.len() < text.len());
        assert_eq!(header(&gz, "content-encoding").as_deref(), Some("gzip"));
        assert_eq!(header(&gz, "vary").as_deref(), Some("accept-encoding"));
        assert_eq!(header(&plain, "vary").as_deref(), Some("accept-encoding"));
        assert!(header(&gz, "etag").unwrap().ends_with("-gz\""));
        assert_ne!(header(&plain, "etag"), header(&gz, "etag"));
        assert_eq!(answer(r, "/notes.txt", &header(&gz, "etag").unwrap(), "gzip", false, false, &[]).unwrap().0, 304);
        assert_eq!(get("/notes.txt", "gzip;q=0").2.len(), text.len());
        assert_eq!(get("/notes.txt", "identity").2.len(), text.len());
        let png = get("/logo.png", "gzip");
        assert_eq!(header(&png, "content-encoding"), None);
        assert_eq!(header(&png, "vary"), None);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_head_request_keeps_the_length_and_sends_no_body() {
        let root = std::env::temp_dir().join(format!("pursc-assets-head-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("index.html"), "<!doctype html>hello").unwrap();
        let r = root.to_str().unwrap();
        let head = answer(r, "/", "", "", false, true, &[]).unwrap();
        assert_eq!(head.2.len(), 0);
        assert_eq!(header(&head, "content-length").as_deref(), Some("20"));
        assert_eq!(header(&head, "content-type").as_deref(), Some("text/html; charset=utf-8"));
        assert_eq!(answer(r, "/", "", "", false, false, &[]).unwrap().2.len(), 20);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn extra_headers_reach_a_file_a_304_and_replace_a_default() {
        let root = std::env::temp_dir().join(format!("pursc-assets-extra-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("app.js"), "js").unwrap();
        let r = root.to_str().unwrap();
        let extra = vec![
            (b"strict-transport-security".to_vec(), b"max-age=31536000".to_vec()),
            (b"cache-control".to_vec(), b"public, max-age=60".to_vec()),
        ];
        let out = answer(r, "/app.js", "", "", false, false, &extra).unwrap();
        assert_eq!(header(&out, "strict-transport-security").as_deref(), Some("max-age=31536000"));
        assert_eq!(header(&out, "cache-control").as_deref(), Some("public, max-age=60"));
        assert_eq!(out.1.iter().filter(|(k, _)| k == b"cache-control").count(), 1);
        let tag = header(&out, "etag").unwrap();
        let not_modified = answer(r, "/app.js", &tag, "", false, false, &extra).unwrap();
        assert_eq!(not_modified.0, 304);
        assert_eq!(header(&not_modified, "strict-transport-security").as_deref(), Some("max-age=31536000"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn reads_accept_encoding_like_a_browser_sends_it() {
        assert!(accepts_gzip("gzip, deflate, br"));
        assert!(accepts_gzip("GZIP"));
        assert!(!accepts_gzip(""));
        assert!(!accepts_gzip("br, deflate"));
        assert!(!accepts_gzip("gzip;q=0"));
        assert!(!accepts_gzip("gzip;q=0.0"));
        assert!(accepts_gzip("gzip;q=0.5"));
        assert!(!accepts_gzip("x-gzip"));
    }
}
