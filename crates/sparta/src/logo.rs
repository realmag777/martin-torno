//! The logo of the top bar. It is an ordinary file next to the exe
//! (`assets\logo.svg` unless `logo_path` in settings.json says otherwise),
//! so the gym can replace it without a new build. The picture compiled into
//! the exe is only the seed for a missing default file and the fallback for
//! an unreadable one.

use std::fs;
use std::path::{Path, PathBuf};

use crate::web::Ui;

/// Default value of `logo_path`, relative to the folder of the exe.
pub const DEFAULT_PATH: &str = "assets/logo.svg";

/// A logo larger than this is not served; it would slow every page load.
const MAX_BYTES: usize = 2 * 1024 * 1024;

const SVG: &str = "image/svg+xml";

/// Content type of a logo file by its extension; `None` for a file type the
/// browser cannot show as a picture.
pub fn mime_for(path: &Path) -> Option<&'static str> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    match extension.as_str() {
        "svg" => Some(SVG),
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        _ => None,
    }
}

/// Where the configured logo lives. A relative path starts at the exe folder.
pub fn resolve(base: &Path, logo_path: &str) -> PathBuf {
    let trimmed = logo_path.trim();
    let configured = Path::new(if trimmed.is_empty() { DEFAULT_PATH } else { trimmed });
    if configured.is_absolute() {
        configured.to_path_buf()
    } else {
        base.join(configured)
    }
}

fn embedded() -> Vec<u8> {
    Ui::get("logo.svg").map(|file| file.data.into_owned()).unwrap_or_default()
}

/// Write the built-in logo to the default place when nothing is there yet.
/// A custom `logo_path` is never created: a missing custom file is the
/// installer's mistake and is reported in the log instead.
/// Returns `true` when the file was written.
pub fn ensure_default(base: &Path, logo_path: &str) -> std::io::Result<bool> {
    let target = resolve(base, logo_path);
    if target.exists() {
        return Ok(false);
    }
    if target != resolve(base, DEFAULT_PATH) {
        log::warn!("logo file {} does not exist; the built-in logo is shown", target.display());
        return Ok(false);
    }
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&target, embedded())?;
    Ok(true)
}

/// Bytes and content type of the logo to show: the configured file, or the
/// built-in one when the file is missing, empty, too large or not a picture.
pub fn load(base: &Path, logo_path: &str) -> (Vec<u8>, &'static str) {
    let path = resolve(base, logo_path);
    if let Some(mime) = mime_for(&path) {
        if let Ok(bytes) = fs::read(&path) {
            if !bytes.is_empty() && bytes.len() <= MAX_BYTES {
                return (bytes, mime);
            }
        }
    }
    (embedded(), SVG)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Temp(PathBuf);

    impl Temp {
        fn new(name: &str) -> Temp {
            let dir = std::env::temp_dir().join(format!("sparta-logo-test-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Temp(dir)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn content_type_follows_the_extension() {
        assert_eq!(mime_for(Path::new("assets/logo.SVG")), Some("image/svg+xml"));
        assert_eq!(mime_for(Path::new("C:\\x\\logo.png")), Some("image/png"));
        assert_eq!(mime_for(Path::new("logo.jpeg")), Some("image/jpeg"));
        assert_eq!(mime_for(Path::new("logo.exe")), None);
        assert_eq!(mime_for(Path::new("logo")), None);
    }

    #[test]
    fn relative_paths_start_at_the_exe_folder() {
        let base = Path::new("C:\\SpartaGym");
        assert_eq!(resolve(base, "assets/logo.svg"), base.join("assets/logo.svg"));
        assert_eq!(resolve(base, "  "), base.join(DEFAULT_PATH));
        assert_eq!(resolve(base, "D:\\logos\\gym.png"), PathBuf::from("D:\\logos\\gym.png"));
    }

    #[test]
    fn default_logo_is_created_once_and_never_overwritten() {
        let temp = Temp::new("default");
        assert!(ensure_default(&temp.0, DEFAULT_PATH).unwrap());
        let file = temp.0.join("assets").join("logo.svg");
        let built_in = fs::read(&file).unwrap();
        assert!(String::from_utf8_lossy(&built_in).contains("<svg"));

        // The gym replaces the file: the next start keeps it.
        fs::write(&file, "<svg xmlns='http://www.w3.org/2000/svg'/>").unwrap();
        assert!(!ensure_default(&temp.0, DEFAULT_PATH).unwrap());
        let (bytes, mime) = load(&temp.0, DEFAULT_PATH);
        assert_eq!(mime, "image/svg+xml");
        assert_eq!(String::from_utf8_lossy(&bytes), "<svg xmlns='http://www.w3.org/2000/svg'/>");
    }

    #[test]
    fn missing_or_wrong_custom_logo_falls_back_to_the_built_in_one() {
        let temp = Temp::new("custom");
        // A custom path is not created by the program.
        assert!(!ensure_default(&temp.0, "brand/gym.png").unwrap());
        assert!(!temp.0.join("brand").exists());
        let (bytes, mime) = load(&temp.0, "brand/gym.png");
        assert_eq!(mime, "image/svg+xml");
        assert!(String::from_utf8_lossy(&bytes).contains("<svg"));

        // A file that is not a picture is ignored too.
        fs::write(temp.0.join("notes.txt"), "hello").unwrap();
        assert_eq!(load(&temp.0, "notes.txt").1, "image/svg+xml");

        // A custom picture is served as it is.
        fs::create_dir_all(temp.0.join("brand")).unwrap();
        fs::write(temp.0.join("brand").join("gym.png"), [0x89, b'P', b'N', b'G']).unwrap();
        let (bytes, mime) = load(&temp.0, "brand/gym.png");
        assert_eq!((bytes.len(), mime), (4, "image/png"));
    }
}
