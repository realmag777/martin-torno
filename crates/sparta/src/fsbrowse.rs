//! Folder browser for the settings screen. A web page cannot learn a real
//! path from the browser's own file dialog, so the program lists folders
//! itself and the operator picks one in the interface. Only folder names are
//! ever returned, never file names or contents.

use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub path: String,
}

#[derive(Debug, Serialize)]
pub struct Listing {
    /// The folder shown; empty for the list of drives.
    pub path: String,
    /// Where "up" leads; `None` at the list of drives.
    pub parent: Option<String>,
    pub dirs: Vec<Entry>,
}

/// Folders Windows keeps for itself; listing them only confuses.
fn hidden(name: &str) -> bool {
    name.starts_with('$') || name.starts_with('.') || name.eq_ignore_ascii_case("System Volume Information")
}

/// Starting points: the drives, plus the home folder of the user.
pub fn roots() -> Listing {
    let mut dirs = Vec::new();
    if cfg!(windows) {
        for letter in b'A'..=b'Z' {
            let root = format!("{}:\\", letter as char);
            if Path::new(&root).is_dir() {
                dirs.push(Entry { name: root.clone(), path: root });
            }
        }
    } else {
        dirs.push(Entry { name: "/".to_string(), path: "/".to_string() });
    }
    if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
        let home = PathBuf::from(home);
        if home.is_dir() {
            let text = home.to_string_lossy().into_owned();
            dirs.push(Entry { name: text.clone(), path: text });
        }
    }
    Listing { path: String::new(), parent: None, dirs }
}

/// Sub-folders of an absolute folder, sorted without regard to case.
/// `None` when the path is not an absolute existing folder.
pub fn list(path: &str) -> Option<Listing> {
    let dir = Path::new(path.trim());
    if !dir.is_absolute() || !dir.is_dir() {
        return None;
    }
    let mut dirs: Vec<Entry> = fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|entry| entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false))
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            if hidden(&name) {
                return None;
            }
            Some(Entry { path: entry.path().to_string_lossy().into_owned(), name })
        })
        .collect();
    dirs.sort_by_key(|entry| entry.name.to_lowercase());
    // Above a drive root comes the list of drives.
    let parent = dir.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    Some(Listing {
        path: dir.to_string_lossy().into_owned(),
        parent: Some(parent),
        dirs,
    })
}

/// Whether a text can be the name of a new folder.
pub fn valid_name(name: &str) -> bool {
    let name = name.trim();
    !name.is_empty()
        && name.len() <= 100
        && name != "."
        && name != ".."
        && !name.ends_with('.')
        && !name.chars().any(|c| c.is_control() || "\\/:*?\"<>|".contains(c))
}

/// Create a folder inside an existing absolute folder and return its path.
pub fn make_dir(parent: &str, name: &str) -> Result<String, &'static str> {
    let parent = Path::new(parent.trim());
    if !parent.is_absolute() || !parent.is_dir() {
        return Err("error.dir_invalid");
    }
    if !valid_name(name) {
        return Err("error.dir_name_invalid");
    }
    let target = parent.join(name.trim());
    fs::create_dir_all(&target).map_err(|err| {
        log::warn!("cannot create folder {}: {err}", target.display());
        "error.dir_invalid"
    })?;
    Ok(target.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Temp(PathBuf);

    impl Temp {
        fn new(name: &str) -> Temp {
            let dir = std::env::temp_dir().join(format!("sparta-fs-test-{}-{name}", std::process::id()));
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
    fn lists_only_folders_sorted_and_without_system_ones() {
        let temp = Temp::new("list");
        for name in ["beta", "Alpha", "$RECYCLE.BIN", ".git", "gamma"] {
            fs::create_dir_all(temp.0.join(name)).unwrap();
        }
        fs::write(temp.0.join("file.txt"), "x").unwrap();
        let listing = list(&temp.0.to_string_lossy()).unwrap();
        let names: Vec<&str> = listing.dirs.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["Alpha", "beta", "gamma"]);
        assert_eq!(listing.dirs[0].path, temp.0.join("Alpha").to_string_lossy());
        assert_eq!(listing.parent.as_deref(), temp.0.parent().map(|p| p.to_string_lossy().into_owned()).as_deref());
    }

    #[test]
    fn rejects_relative_missing_and_file_paths() {
        let temp = Temp::new("reject");
        fs::write(temp.0.join("file.txt"), "x").unwrap();
        assert!(list("relative\\folder").is_none());
        assert!(list(&temp.0.join("missing").to_string_lossy()).is_none());
        assert!(list(&temp.0.join("file.txt").to_string_lossy()).is_none());
        assert!(list("").is_none());
    }

    #[test]
    fn roots_offer_somewhere_to_start() {
        let listing = roots();
        assert_eq!(listing.path, "");
        assert!(listing.parent.is_none());
        assert!(!listing.dirs.is_empty());
    }

    #[test]
    fn new_folders_need_a_plain_name() {
        let temp = Temp::new("mkdir");
        let parent = temp.0.to_string_lossy().into_owned();
        let made = make_dir(&parent, " Sparta Copias ").unwrap();
        assert!(Path::new(&made).is_dir());
        assert!(made.ends_with("Sparta Copias"));
        for bad in ["", "..", "a\\b", "a/b", "c:", "que?", "fin."] {
            assert_eq!(make_dir(&parent, bad), Err("error.dir_name_invalid"), "{bad:?}");
        }
        assert_eq!(make_dir("no\\such", "x"), Err("error.dir_invalid"));
    }
}
