//! `file://` resource loading via `std::fs`.

use crate::{ErrorCode, LoadError, Response, SchemeHandler, Url};

/// `SchemeHandler` for `file://`. No sandboxing of any kind - a host that
/// needs to restrict filesystem access (deny paths outside an app bundle,
/// etc.) should register its own handler for `file` instead of relying on
/// this one (see [`crate::ResourceLoaderBuilder::register`]).
pub struct FileSchemeHandler;

impl SchemeHandler for FileSchemeHandler {
    fn schemes(&self) -> &[&str] {
        &["file"]
    }

    fn get(&self, url: &Url) -> Result<Response, LoadError> {
        let path = url.to_file_path().map_err(|_| LoadError {
            code: ErrorCode::Io,
            message: format!("not a valid file:// URL: {url}"),
        })?;
        let bytes = std::fs::read(&path).map_err(LoadError::from_io)?;
        let content_type = guess_content_type(&path);
        Ok(Response::new(bytes, content_type))
    }
}

/// A small, dependency-free extension -> MIME map covering what CSS/HTML
/// resource loading actually needs (images, fonts, style/script/text). Not
/// exhaustive - `Response::content_type` is `None` for anything else; a
/// consumer that cares (e.g. image decode) can still sniff the bytes.
fn guess_content_type(path: &std::path::Path) -> Option<String> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let mime = match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "css" => "text/css",
        "js" | "mjs" => "text/javascript",
        "html" | "htm" => "text/html",
        "json" => "application/json",
        "txt" => "text/plain",
        _ => return None,
    };
    Some(mime.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_an_existing_file_and_guesses_its_content_type() {
        let dir = std::env::temp_dir();
        let path = dir.join(format!("rwg-resources-test-{}.png", std::process::id()));
        std::fs::write(&path, b"\x89PNG\r\n").unwrap();
        let url = Url::from_file_path(&path).unwrap();

        let resp = FileSchemeHandler.get(&url).unwrap();
        assert_eq!(resp.bytes, b"\x89PNG\r\n");
        assert_eq!(resp.content_type.as_deref(), Some("image/png"));

        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn content_types_by_extension_case_insensitively() {
        let ct = |name: &str| guess_content_type(std::path::Path::new(name));
        for (name, mime) in [
            ("a.png", "image/png"),
            ("a.JPG", "image/jpeg"),
            ("a.jpeg", "image/jpeg"),
            ("a.gif", "image/gif"),
            ("a.webp", "image/webp"),
            ("a.bmp", "image/bmp"),
            ("a.svg", "image/svg+xml"),
            ("a.ico", "image/x-icon"),
            ("a.woff", "font/woff"),
            ("a.woff2", "font/woff2"),
            ("a.ttf", "font/ttf"),
            ("a.otf", "font/otf"),
            ("a.css", "text/css"),
            ("a.js", "text/javascript"),
            ("a.MJS", "text/javascript"),
            ("a.html", "text/html"),
            ("a.htm", "text/html"),
            ("a.json", "application/json"),
            ("a.txt", "text/plain"),
        ] {
            assert_eq!(ct(name).as_deref(), Some(mime), "{name}");
        }
        assert_eq!(ct("a.xyz"), None, "unknown extension");
        assert_eq!(ct("Makefile"), None, "no extension");
    }

    /// A `file:` URL with no local path behind it is an I/O error, not a
    /// panic.
    #[test]
    fn a_url_without_a_local_path_is_rejected() {
        // Windows needs a drive letter; elsewhere a non-local host fails
        let src = if cfg!(windows) {
            "file:///no/drive/letter.txt"
        } else {
            "file://remote.example/x.txt"
        };
        let err = FileSchemeHandler
            .get(&Url::parse(src).unwrap())
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::Io);
        assert!(
            err.message.contains("not a valid file:// URL"),
            "{}",
            err.message
        );
    }

    #[test]
    fn a_missing_file_is_not_found() {
        let dir = std::env::temp_dir();
        let path = dir.join("rwg-resources-does-not-exist.png");
        let url = Url::from_file_path(&path).unwrap();
        let err = FileSchemeHandler.get(&url).unwrap_err();
        assert_eq!(err.code, ErrorCode::NotFound);
    }
}
