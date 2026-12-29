//! Sirve la página (el frontend compilado por `trunk build`) desde el mismo servidor que
//! la API. Así la página y la API tienen el mismo origen, que es lo que necesitan la
//! cookie de sesión y las rutas relativas `/api/v1/...` del frontend.

use std::fs;
use std::path::{Component, Path, PathBuf};

use super::http::{json_error, static_response};

const INDEX: &str = "index.html";

pub(crate) fn serve_static(dir: &Path, path: &str) -> Vec<u8> {
    let Some(file) = file_for_path(dir, path) else {
        return json_error(404, &format!("no existe {}", path)).into_bytes();
    };
    match fs::read(&file) {
        Ok(bytes) => {
            let file_name = file
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("");
            static_response(content_type(file_name), cache_control(file_name), &bytes)
        }
        Err(_) if path == "/" => json_error(
            404,
            "no se encontró la página: compilá el frontend con `trunk build` \
             o indicá su carpeta en STATIC_DIR",
        )
        .into_bytes(),
        Err(_) => json_error(404, &format!("no existe {}", path)).into_bytes(),
    }
}

fn file_for_path(dir: &Path, path: &str) -> Option<PathBuf> {
    let relative = path.trim_start_matches('/');
    let relative = if relative.is_empty() { INDEX } else { relative };
    let safe = Path::new(relative)
        .components()
        .all(|component| matches!(component, Component::Normal(_)));
    safe.then(|| dir.join(relative))
}

fn content_type(file_name: &str) -> &'static str {
    let extension = file_name
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase())
        .unwrap_or_default();
    match extension.as_str() {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "wasm" => "application/wasm",
        "png" => "image/png",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        _ => "application/octet-stream",
    }
}

fn cache_control(file_name: &str) -> &'static str {
    if has_trunk_hash(file_name) {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    }
}

fn has_trunk_hash(file_name: &str) -> bool {
    let stem = file_name.split('.').next().unwrap_or("");
    let stem = stem.strip_suffix("_bg").unwrap_or(stem);
    stem.rsplit_once('-')
        .is_some_and(|(_, hash)| hash.len() == 16 && hash.chars().all(|c| c.is_ascii_hexdigit()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Una carpeta temporal con un index.html y un js, distinta para cada test.
    fn static_dir() -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "lma-static-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("index.html"), "<h1>LMA</h1>").unwrap();
        fs::write(dir.join("app-cddd52580d6ecfb3.js"), "console.log(1)").unwrap();
        dir
    }

    fn head(response: &[u8]) -> String {
        let text = String::from_utf8_lossy(response);
        text.split_once("\r\n\r\n").unwrap().0.to_string()
    }

    #[test]
    fn test_root_serves_index() {
        let response = serve_static(&static_dir(), "/");
        assert!(head(&response).starts_with("HTTP/1.1 200 OK"));
        assert!(head(&response).contains("Content-Type: text/html; charset=utf-8"));
        assert!(head(&response).contains("Cache-Control: no-cache"));
        assert!(response.ends_with(b"<h1>LMA</h1>"));
    }

    #[test]
    fn test_hashed_file_is_cached() {
        let response = serve_static(&static_dir(), "/app-cddd52580d6ecfb3.js");
        assert!(head(&response).contains("Content-Type: text/javascript"));
        assert!(head(&response).contains("immutable"));
    }

    #[test]
    fn test_missing_file_is_not_found() {
        assert!(serve_static(&static_dir(), "/nada.js").starts_with(b"HTTP/1.1 404"));
    }

    #[test]
    fn test_missing_dir_explains_what_to_do() {
        let response = serve_static(Path::new("/no/existe"), "/");
        assert!(response.starts_with(b"HTTP/1.1 404"));
        assert!(String::from_utf8_lossy(&response).contains("trunk build"));
    }

    #[test]
    fn test_cannot_leave_the_folder() {
        let dir = static_dir();
        fs::write(dir.parent().unwrap().join("secreto.txt"), "clave").unwrap();
        for path in ["/../secreto.txt", "/./index.html", "/a/../../secreto.txt"] {
            assert!(file_for_path(&dir, path).is_none(), "{}", path);
        }
        // Un "/" de más no saca de la carpeta: se ignora.
        assert_eq!(
            file_for_path(&dir, "//index.html"),
            Some(dir.join("index.html"))
        );
    }

    #[test]
    fn test_content_type() {
        assert_eq!(content_type("app_bg.wasm"), "application/wasm");
        assert_eq!(content_type("STYLE.CSS"), "text/css; charset=utf-8");
        assert_eq!(content_type("logo-fiuba.png"), "image/png");
        assert_eq!(content_type("sin-extension"), "application/octet-stream");
    }

    #[test]
    fn test_has_trunk_hash() {
        assert!(has_trunk_hash("lma-frontend-cddd52580d6ecfb3.js"));
        assert!(has_trunk_hash("lma-frontend-cddd52580d6ecfb3_bg.wasm"));
        assert!(has_trunk_hash("style-7560a713dfc71d3f.css"));
        assert!(!has_trunk_hash("index.html"));
        assert!(!has_trunk_hash("logo-fiuba.png"));
    }
}
