/// The `content-type` for a file name, by extension: pursc's dev server and `Pursc.HTTP.Static` share it.
pub fn content_type(name: &str) -> &'static str {
    match extension(name) {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript",
        "css" => "text/css",
        "json" | "map" => "application/json",
        "webmanifest" => "application/manifest+json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "wasm" => "application/wasm",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "xml" => "application/xml; charset=utf-8",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// Whether a file of this name is worth compressing: text, data and wasm, but not images, fonts or video, which are
/// already compressed. `pursc build --embed` and `Pursc.HTTP.Static` share the list, so a file embedded with a gzip
/// copy is one the server offers it for.
pub fn compressible(name: &str) -> bool {
    matches!(extension(name), "html" | "css" | "js" | "mjs" | "json" | "map" | "webmanifest" | "svg" | "xml" | "txt" | "wasm")
}

fn extension(name: &str) -> &str {
    name.rsplit_once('.').map_or("", |(_, ext)| ext)
}
