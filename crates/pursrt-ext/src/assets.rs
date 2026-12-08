//! `Pursc.HTTP.Static`: files under a directory, read from disk, or from the copy `pursc build --embed <dir>`
//! linked into the program when the directory is that one. Each answer carries an ETag, revalidated with 304.
use super::*;
use crate::http::{percent_decode, reply_whole, Out};
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::UNIX_EPOCH;

struct Embedded {
    root: &'static str,
    files: HashMap<&'static str, (&'static [u8], String)>,
}

/// The `pursc_embed` data the compiler links in: `[u64 size][u32 n][root]` then `[u32 n][path][u64 n][bytes]` per file.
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
        let mut take = |n: usize| rest.split_at_checked(n).map(|(a, b)| { rest = b; a });
        let mut field = |len: usize| take(len).map(|n| n.iter().rev().fold(0usize, |a, &b| a << 8 | b as usize)).and_then(&mut take);
        let root = std::str::from_utf8(field(4)?).ok()?;
        let mut files = HashMap::new();
        while let Some(name) = field(4) {
            let bytes = field(8)?;
            let hash = bytes.iter().fold(0xcbf29ce484222325u64, |h, &b| (h ^ b as u64).wrapping_mul(0x100000001b3));
            files.insert(std::str::from_utf8(name).ok()?, (bytes, format!("\"{:x}-{hash:x}\"", bytes.len())));
        }
        Some(Embedded { root, files })
    }).as_ref()
}

/// The bytes and ETag of `rel` under `root`, from the embedded copy of `root` when there is one.
fn file(root: &str, rel: &str) -> Option<(Cow<'static, [u8]>, String)> {
    if let Some(e) = embedded().filter(|e| e.root == root) {
        return e.files.get(rel).map(|(b, tag)| (Cow::Borrowed(*b), tag.clone()));
    }
    let path = std::path::Path::new(root).join(rel);
    let meta = std::fs::metadata(&path).ok().filter(|m| m.is_file())?;
    let time = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_nanos();
    Some((Cow::Owned(std::fs::read(&path).ok()?), format!("\"{:x}-{time:x}\"", meta.len())))
}

/// Whether a file name carries a content hash (`app-3f9a1c2b.js`, `chunk.8d2e4f61a0.css`): a last stem segment of
/// 8 or more letters, digits and `_` with a digit in it. Such a file never changes, so browsers may cache it for good.
fn hashed(name: &str) -> bool {
    let stem = name.rsplit('/').next().and_then(|f| f.rsplit_once('.')).map_or("", |(s, _)| s);
    let h = stem.rsplit(['-', '.']).next().unwrap_or("");
    h.len() >= 8 && h.len() < stem.len() && h.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') && h.bytes().any(|b| b.is_ascii_digit())
}

/// The answer for `path`: the file, `<dir>/index.html` for a directory, and with `spa` the root's `index.html` for
/// a path whose last segment has no extension. `None` for no file, or a path that would leave `root`.
fn answer(root: &str, path: &str, if_none_match: &str, spa: bool) -> Option<Out> {
    let rel = percent_decode(path.trim_start_matches('/').as_bytes())?;
    if rel.starts_with('/') || rel.contains(['\\', '\0']) || rel.split('/').any(|s| s == "..") { return None }
    let root = root.trim_start_matches("./").trim_end_matches('/');
    let dir_index = if rel.is_empty() || rel.ends_with('/') { format!("{rel}index.html") } else { format!("{rel}/index.html") };
    let route = spa && !rel.rsplit('/').next().unwrap_or("").contains('.');
    let (name, (body, tag)) = [rel.as_str(), &dir_index, if route { "index.html" } else { "" }]
        .into_iter()
        .filter(|n| !n.is_empty())
        .find_map(|n| file(root, n).map(|f| (n.to_string(), f)))?;
    let cache: &[u8] = if hashed(&name) { b"public, max-age=31536000, immutable" } else { b"no-cache" };
    let mut headers = vec![(b"etag".to_vec(), tag.clone().into_bytes()), (b"cache-control".to_vec(), cache.to_vec())];
    if if_none_match == tag { return Some((304, headers, vec![])) }
    headers.push((b"content-type".to_vec(), crate::mime::content_type(&name).as_bytes().to_vec()));
    Some((200, headers, body.into_owned()))
}

/// `serveFileFx reply root path ifNoneMatch spa`: answers `reply` and gives `true`, or `false` with no file.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_serve_file(r: u64, root: u64, path: u64, inm: u64, spa: u64) -> u64 {
    effect(serve_file_code, &[r, root, path, inm, spa])
}

extern "C-unwind" fn serve_file_code(f: u64, _: u64) -> u64 {
    unsafe {
        match answer(&text(cap(f, 1)), &text(cap(f, 2)), &text(cap(f, 3)), cap(f, 4) == TRUE) {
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
    use super::{answer, hashed};

    #[test]
    fn serves_files_index_pages_and_spa_routes_inside_root() {
        let root = std::env::temp_dir().join(format!("pursc-assets-{}", std::process::id()));
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::write(root.join("index.html"), "home").unwrap();
        std::fs::write(root.join("docs/index.html"), "docs").unwrap();
        std::fs::write(root.join("app.js"), "js").unwrap();
        let r = root.to_str().unwrap();
        let get = |p: &str, spa| answer(r, p, "", spa).map(|(s, h, b)| (s, String::from_utf8(b).unwrap(), h));
        let (s, body, h) = get("/app.js", false).unwrap();
        assert_eq!((s, body.as_str()), (200, "js"));
        assert!(h.iter().any(|(k, v)| k == b"content-type" && v == b"text/javascript"));
        let tag = String::from_utf8(h.iter().find(|(k, _)| k == b"etag").unwrap().1.clone()).unwrap();
        assert_eq!(answer(r, "/app.js", &tag, false).unwrap().0, 304);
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
}
