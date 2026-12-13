//! Browser builds. purs compiles `src/` and `web/` to ES modules in `output/`, and pursc adds `output/pursc-web.js`, which
//! runs `web.main`. Bundling, CSS and minifying belong to the project's own tools: `web.build` commands run
//! after `pursc build --web`, and `web.dev` commands (watchers) beside `pursc serve`, both with `node_modules/.bin` on
//! PATH, then `web.hash` gives the files the pages load content-hashed names. `pursc serve` serves the page unbundled,
//! `/index.js` from `output/`, reloads it after each rebuild and swaps its stylesheets in place when only CSS changed.
use crate::pkg::manifest::Web;
use anyhow::{Context, Result, ensure};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
    thread,
};

const ENTRY: &str = "pursc-web.js";
/// Reloads the page on `reload`; on `css` swaps each stylesheet for a fresh copy, so the page keeps its state.
const RELOAD: &str = "<script type=\"module\">new EventSource(\"/__pursc/reload\").onmessage = e => {\
if (e.data !== \"css\") return location.reload();\
for (const l of document.querySelectorAll('link[rel=\"stylesheet\"]')) {\
const n = l.cloneNode(), u = new URL(l.href); u.searchParams.set(\"pursc\", Date.now()); n.href = u;\
n.onload = n.onerror = () => l.remove(); l.after(n);\
}};</script>";

/// Writes `output/pursc-web.js`, the module that starts the app: the entry for a bundler, or for the page in dev.
pub fn entry(dir: &Path, web: &Web) -> Result<()> {
    Ok(fs::write(dir.join("output").join(ENTRY), format!("import {{ main }} from \"./{}/index.js\";\nmain();\n", web.main))?)
}

/// A shell command run in `dir` with the project's `node_modules/.bin` first on PATH, as npm scripts do.
pub fn shell(dir: &Path, cmd: &str) -> Command {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let path = std::env::join_paths(std::iter::once(dir.join("node_modules/.bin")).chain(std::env::split_paths(&path))).unwrap_or(path);
    let mut c = Command::new("sh");
    c.current_dir(dir).env("PATH", path).args(["-c", cmd]);
    c
}

/// Copies `web.public` into `out`, runs the `web.build` commands in order and, with `web.hash`, gives the files the
/// pages reference content-hashed names. Returns the renames, `(old, new)` paths relative to `out`.
pub fn build(dir: &Path, web: &Web, out: &Path) -> Result<Vec<(String, String)>> {
    entry(dir, web)?;
    fs::create_dir_all(out)?;
    copy_tree(&dir.join(&web.public), out)?;
    for cmd in &web.build {
        ensure!(shell(dir, cmd).status().with_context(|| format!("running {cmd}"))?.success(), "web.build command failed: {cmd}");
    }
    if web.hash { hash_assets(out) } else { Ok(vec![]) }
}

fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    let Ok(entries) = fs::read_dir(from) else { return Ok(()) };
    for entry in entries {
        let src = entry?.path();
        let dst = to.join(src.file_name().context("unnamed file")?);
        if src.is_dir() {
            fs::create_dir_all(&dst)?;
            copy_tree(&src, &dst)?;
        } else {
            fs::copy(&src, &dst)?;
        }
    }
    Ok(())
}

/// The dev server's open live-reload streams.
pub struct Reloader(Arc<Mutex<Vec<TcpStream>>>);

impl Reloader {
    /// Reloads open pages.
    pub fn reload(&self) { self.send(b"data: reload\n\n") }

    /// Swaps open pages' stylesheets in place, keeping their state.
    pub fn restyle(&self) { self.send(b"data: css\n\n") }

    fn send(&self, msg: &[u8]) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).retain_mut(|c| c.write_all(msg).is_ok());
    }
}

/// Serves `roots` (first match wins, and a page request for an extensionless path gets `index.html` for
/// client-side routes), `/output/` from `output`, and `/index.js` as the unbundled entry unless the page brings a
/// bundle of its own, forwarding other requests to `api` when given. HTML pages get the live-reload script.
pub fn listen(port: u16, roots: Vec<PathBuf>, output: PathBuf, api: Option<String>, bundled: bool) -> Result<Reloader> {
    let listener = TcpListener::bind(("127.0.0.1", port)).with_context(|| format!("listening on port {port}"))?;
    let clients = Arc::new(Mutex::new(vec![]));
    let reloader = Reloader(clients.clone());
    let site = Arc::new((roots, output, api, bundled));
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (site, clients) = (site.clone(), clients.clone());
            thread::spawn(move || respond(stream, &site.0, &site.1, site.2.as_deref(), site.3, &clients));
        }
    });
    Ok(reloader)
}

fn respond(mut s: TcpStream, roots: &[PathBuf], output: &Path, api: Option<&str>, bundled: bool, clients: &Mutex<Vec<TcpStream>>) -> io::Result<()> {
    let mut reader = BufReader::new(s.try_clone()?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let (mut head, mut page, mut len) = (line.clone(), false, 0);
    let mut header = String::new();
    while reader.read_line(&mut header)? > 2 {
        let lower = header.to_ascii_lowercase();
        page |= lower.starts_with("accept:") && lower.contains("text/html");
        if let Some(n) = lower.strip_prefix("content-length:") { len = n.trim().parse().unwrap_or(0) }
        if !lower.starts_with("connection:") { head += &header }
        header.clear();
    }
    let path = line.split_whitespace().nth(1).unwrap_or("/").split(['?', '#']).next().unwrap_or("/");
    if path == "/__pursc/reload" {
        s.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncache-control: no-store\r\n\r\n")?;
        clients.lock().unwrap_or_else(|e| e.into_inner()).push(s);
        return Ok(());
    }
    let rel = path.trim_start_matches('/');
    let file = |p: PathBuf| if p.is_dir() { p.join("index.html") } else { p };
    let found = if rel.split('/').any(|p| p == "..") {
        None
    } else if path == "/index.js" && !bundled {
        Some((PathBuf::from(ENTRY), format!("import \"/output/{ENTRY}\";\n").into_bytes()))
    } else {
        let spa = page && !rel.rsplit('/').next().unwrap_or("").contains('.');
        roots.iter().map(|r| file(r.join(rel)))
            .chain(rel.strip_prefix("output/").map(|o| output.join(o)))
            .chain(roots.iter().filter(|_| spa).map(|r| r.join("index.html")))
            .find(|p| p.is_file())
            .and_then(|p| fs::read(&p).ok().map(|b| (p, b)))
    };
    let Some((p, mut body)) = found else {
        let Some(mut up) = api.and_then(|a| TcpStream::connect(a).ok()) else {
            let status = if api.is_some() { "502 Bad Gateway" } else { "404 Not Found" };
            return write!(s, "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{status}", status.len());
        };
        write!(up, "{head}connection: close\r\n\r\n")?;
        io::copy(&mut reader.take(len), &mut up)?;
        return io::copy(&mut up, &mut s).map(drop);
    };
    let ty = crate::mime::content_type(&p.to_string_lossy());
    if ty.starts_with("text/html") {
        let html = String::from_utf8_lossy(&body);
        body = match html.rfind("</body>") {
            Some(i) => format!("{}{RELOAD}{}", &html[..i], &html[i..]),
            None => format!("{html}{RELOAD}"),
        }.into_bytes();
    }
    write!(s, "HTTP/1.1 200 OK\r\ncontent-type: {ty}\r\ncontent-length: {}\r\ncache-control: no-store\r\nconnection: close\r\n\r\n", body.len())?;
    s.write_all(&body)
}

/// `web.hash`: renames each file in `out` that an HTML or CSS file there references (scripts, stylesheets, fonts,
/// images) to `name-<hash>.ext`, from its content, and rewrites the references. A stylesheet's references are
/// rewritten before it is hashed, so a changed font changes the CSS's name too. HTML pages keep their names, as do
/// files nothing references (`robots.txt`, `favicon.ico` found by convention) and names already hashed. Earlier
/// builds' hashed copies of a renamed file are removed. References inside scripts are not followed.
pub fn hash_assets(out: &Path) -> Result<Vec<(String, String)>> {
    let mut files = vec![];
    list_files(out, "", &mut files)?;
    let mut refs = BTreeMap::new();
    for rel in files.iter().filter(|f| is_html(f) || f.ends_with(".css")) {
        let text = fs::read_to_string(out.join(rel)).unwrap_or_default();
        let found = references(rel, &text).into_iter().filter(|r| files.contains(&r.target)).collect::<Vec<_>>();
        refs.insert(rel.clone(), (text, found));
    }
    let wanted = refs.values().flat_map(|(_, r)| r.iter().map(|r| r.target.clone())).filter(|t| !is_html(t) && !hashed(t)).collect::<BTreeSet<_>>();
    let mut names = BTreeMap::new();
    let mut visiting = BTreeSet::new();
    for t in &wanted {
        hashed_name(out, t, &refs, &wanted, &mut names, &mut visiting)?;
    }
    for (rel, (text, found)) in &refs {
        if !wanted.contains(rel) && !found.is_empty() {
            let new = rewrite(text, found, &names);
            if &new != text { fs::write(out.join(rel), new)? }
        }
    }
    Ok(names.into_iter().filter(|(a, b)| a != b).collect())
}

type Refs = BTreeMap<String, (String, Vec<Ref>)>;

fn hashed_name(out: &Path, rel: &str, refs: &Refs, wanted: &BTreeSet<String>, names: &mut BTreeMap<String, String>, visiting: &mut BTreeSet<String>) -> Result<String> {
    if let Some(n) = names.get(rel) { return Ok(n.clone()) }
    if !wanted.contains(rel) || !visiting.insert(rel.to_string()) { return Ok(rel.to_string()) }
    let path = out.join(rel);
    let bytes = match refs.get(rel) {
        Some((text, found)) => {
            for r in found { hashed_name(out, &r.target, refs, wanted, names, visiting)?; }
            let new = rewrite(text, found, names);
            if &new != text { fs::write(&path, &new)? }
            new.into_bytes()
        }
        None => fs::read(&path)?,
    };
    let (dir, file) = rel.rsplit_once('/').map_or(("", rel), |(d, f)| (d, f));
    let (stem, ext) = file.rsplit_once('.').map_or((file, None), |(s, e)| (s, Some(e)));
    let new_file = match ext { Some(e) => format!("{stem}-{}.{e}", digest(&bytes)), None => format!("{stem}-{}", digest(&bytes)) };
    let parent = path.parent().context("asset without a directory")?;
    for old in fs::read_dir(parent)?.flatten() {
        let n = old.file_name().to_string_lossy().into_owned();
        let stale = n.strip_prefix(stem).and_then(|r| r.strip_prefix('-')).map(|r| match ext { Some(e) => r.strip_suffix(&format!(".{e}")), None => Some(r) });
        if n != new_file && matches!(stale, Some(Some(h)) if h.len() == 8 && h.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())) {
            fs::remove_file(old.path())?;
        }
    }
    fs::rename(&path, parent.join(&new_file))?;
    let new_rel = if dir.is_empty() { new_file } else { format!("{dir}/{new_file}") };
    names.insert(rel.to_string(), new_rel.clone());
    Ok(new_rel)
}

/// Eight lowercase hex digits of the SHA-256 of `bytes`, taken where they include a digit, so `Pursc.HTTP.Static`
/// recognizes the name as hashed and serves it as immutable.
fn digest(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let hex = Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect::<String>();
    (0..=hex.len() - 8).map(|i| &hex[i..i + 8]).find(|w| w.bytes().any(|b| b.is_ascii_digit())).unwrap_or("00000000").to_string()
}

/// The rule `Pursc.HTTP.Static` uses for content-hashed names (`app-3f9a1c2b.js`, `chunk.8d2e4f61a0.css`).
fn hashed(rel: &str) -> bool {
    let stem = rel.rsplit('/').next().and_then(|f| f.rsplit_once('.')).map_or("", |(s, _)| s);
    let h = stem.rsplit(['-', '.']).next().unwrap_or("");
    h.len() >= 8 && h.len() < stem.len() && h.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') && h.bytes().any(|b| b.is_ascii_digit())
}

fn is_html(rel: &str) -> bool { rel.ends_with(".html") || rel.ends_with(".htm") }

fn list_files(root: &Path, prefix: &str, out: &mut Vec<String>) -> Result<()> {
    for entry in fs::read_dir(root.join(prefix))? {
        let entry = entry?;
        let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
        if entry.file_type()?.is_dir() { list_files(root, &format!("{name}/"), out)? } else { out.push(name) }
    }
    Ok(())
}

/// A URL in a file: the byte range of its path's last segment, and the file in `out` it names.
#[derive(Debug, PartialEq)]
struct Ref {
    at: std::ops::Range<usize>,
    target: String,
}

/// The local URLs in an HTML or CSS file at `rel`: HTML `src`, `href`, `srcset`, `poster` and `content`
/// attributes, and CSS `url(...)` and `@import "..."` (also in HTML `<style>` and `style=`). Absolute URLs
/// (`https:`, `//host`, `data:`) are skipped; `/x` resolves from the root, `x` from the file's directory or the
/// page's `<base href="/...">`.
fn references(rel: &str, text: &str) -> Vec<Ref> {
    let lower = text.to_ascii_lowercase();
    let mut base = rel.rsplit_once('/').map_or(String::new(), |(d, _)| format!("{d}/"));
    let mut urls = vec![];
    if is_html(rel) {
        if let Some(b) = lower.find("<base").and_then(|i| attr_value(text, &lower, i, lower[i..].find('>').map_or(lower.len(), |e| i + e), "href")) {
            if let Some(p) = text[b.clone()].strip_prefix('/') { base = if p.is_empty() || p.ends_with('/') { p.to_string() } else { format!("{p}/") } }
        }
        for name in ["src", "href", "srcset", "poster", "content"] {
            let mut from = 0;
            while let Some(i) = lower[from..].find(&format!("{name}=")).map(|i| i + from) {
                from = i + name.len() + 1;
                let before = lower[..i].bytes().last();
                if !matches!(before, Some(b' ' | b'\t' | b'\n' | b'\r')) || lower[..i].rfind('<') < lower[..i].rfind('>') { continue }
                if let Some(v) = quoted(text, from) {
                    if name == "srcset" {
                        let mut at = v.start;
                        for part in text[v.clone()].split(',') {
                            let lead = part.len() - part.trim_start().len();
                            let url = part.trim_start().split_whitespace().next().unwrap_or("");
                            urls.push(at + lead..at + lead + url.len());
                            at += part.len() + 1;
                        }
                    } else {
                        urls.push(v);
                    }
                }
            }
        }
    }
    let mut from = 0;
    while let Some(i) = lower[from..].find("url(").map(|i| i + from) {
        from = i + 4;
        let start = from + text[from..].len() - text[from..].trim_start().len();
        urls.push(quoted(text, start).unwrap_or_else(|| start..text[start..].find(')').map_or(start, |e| start + e)));
    }
    from = 0;
    while let Some(i) = lower[from..].find("@import").map(|i| i + from) {
        from = i + 7;
        let start = from + text[from..].len() - text[from..].trim_start().len();
        if let Some(v) = quoted(text, start) { urls.push(v) }
    }
    urls.into_iter().filter_map(|r| {
        let url = text[r.clone()].trim();
        let path = url.split(['?', '#']).next().unwrap_or("");
        if path.is_empty() || path.ends_with('/') || path.starts_with("//") || path.split('/').next().is_some_and(|s| s.contains(':')) { return None }
        let start = r.start + (text[r.clone()].len() - text[r.clone()].trim_start().len());
        let file = start + path.rfind('/').map_or(0, |i| i + 1)..start + path.len();
        let joined = match path.strip_prefix('/') { Some(p) => p.to_string(), None => format!("{base}{path}") };
        let mut parts: Vec<&str> = vec![];
        for seg in joined.split('/') {
            match seg { "" | "." => {}, ".." => { parts.pop()?; }, s => parts.push(s) }
        }
        Some(Ref { at: file, target: parts.join("/") })
    }).collect()
}

/// The range of a quoted value starting at `at` (after optional spaces).
fn quoted(text: &str, at: usize) -> Option<std::ops::Range<usize>> {
    let rest = &text[at..];
    let skip = rest.len() - rest.trim_start().len();
    let q = rest[skip..].chars().next().filter(|c| *c == '"' || *c == '\'')?;
    let open = at + skip + 1;
    text[open..].find(q).map(|e| open..open + e)
}

fn attr_value(text: &str, lower: &str, from: usize, to: usize, name: &str) -> Option<std::ops::Range<usize>> {
    let i = lower[from..to].find(&format!("{name}="))? + from + name.len() + 1;
    quoted(text, i)
}

fn rewrite(text: &str, found: &[Ref], names: &BTreeMap<String, String>) -> String {
    let mut sorted = found.iter().filter_map(|r| names.get(&r.target).filter(|n| **n != r.target).map(|n| (r, n.rsplit('/').next().unwrap_or(n)))).collect::<Vec<_>>();
    sorted.sort_by_key(|(r, _)| r.at.start);
    let (mut s, mut last) = (String::with_capacity(text.len()), 0);
    for (r, name) in sorted {
        if r.at.start < last { continue }
        s += &text[last..r.at.start];
        s += name;
        last = r.at.end;
    }
    s + &text[last..]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_local_references_in_html_and_css() {
        let html = r#"<html><head><base href="/app/"><link rel="stylesheet" href="index.css"><link rel="icon" href="data:,">
<script type="module" src="/index.js?v=1"></script><img srcset="img/a.png 1x, img/b.png 2x" src="https://x.com/c.png">
<meta property="og:image" content="/img/og.png"><style>body{background:url('../bg.jpg')}</style></head><p>href=nope.css</p></html>"#;
        let targets = references("index.html", html).into_iter().map(|r| r.target).collect::<Vec<_>>();
        assert_eq!(targets, ["index.js", "app/index.css", "app/img/a.png", "app/img/b.png", "img/og.png", "bg.jpg"]);
        let css = "@import \"base.css\"; @font-face{src:url(../fonts/inter.woff2) format('woff2'),url(\"#x\")}";
        let targets = references("assets/site.css", css).into_iter().map(|r| r.target).collect::<Vec<_>>();
        assert_eq!(targets, ["fonts/inter.woff2", "assets/base.css"]);
    }

    #[test]
    fn hashes_referenced_files_and_rewrites_pages() {
        let out = std::env::temp_dir().join(format!("pursc-hash-{}", std::process::id()));
        let _ = fs::remove_dir_all(&out);
        fs::create_dir_all(out.join("fonts")).unwrap();
        fs::write(out.join("index.html"), r#"<link rel="stylesheet" href="/index.css"><script src="/index.js"></script>"#).unwrap();
        fs::write(out.join("index.css"), "@font-face{src:url(fonts/inter.woff2)}").unwrap();
        fs::write(out.join("index.js"), "main()").unwrap();
        fs::write(out.join("fonts/inter.woff2"), "font-1").unwrap();
        fs::write(out.join("robots.txt"), "").unwrap();
        fs::write(out.join("index-0a1b2c3d.js"), "old build").unwrap();
        let first = hash_assets(&out).unwrap();
        assert_eq!(first.len(), 3);
        let name = |f: &str| first.iter().find(|(a, _)| a == f).unwrap().1.clone();
        assert!(hashed(&name("index.js")) && hashed(&name("fonts/inter.woff2")));
        let html = fs::read_to_string(out.join("index.html")).unwrap();
        assert!(html.contains(&format!("/{}", name("index.css"))) && html.contains(&format!("/{}", name("index.js"))));
        assert!(fs::read_to_string(out.join(name("index.css"))).unwrap().contains(&name("fonts/inter.woff2")));
        assert!(out.join("robots.txt").exists() && !out.join("index-0a1b2c3d.js").exists() && !out.join("index.js").exists());
        // A rebuild with a new font changes the stylesheet's name as well, and drops the old copies.
        fs::write(out.join("index.html"), r#"<link rel="stylesheet" href="/index.css"><script src="/index.js"></script>"#).unwrap();
        fs::write(out.join("index.css"), "@font-face{src:url(fonts/inter.woff2)}").unwrap();
        fs::write(out.join("index.js"), "main()").unwrap();
        fs::write(out.join("fonts/inter.woff2"), "font-2").unwrap();
        let second = hash_assets(&out).unwrap();
        let name2 = |f: &str| second.iter().find(|(a, _)| a == f).unwrap().1.clone();
        assert_eq!(name2("index.js"), name("index.js"));
        assert_ne!(name2("index.css"), name("index.css"));
        assert!(!out.join(name("index.css")).exists() && !out.join(name("fonts/inter.woff2")).exists());
        fs::remove_dir_all(&out).unwrap();
    }
}
