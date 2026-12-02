//! Folder layout. Everything lives next to the executable, so the whole
//! program moves to another computer by copying the folder.

use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct Paths {
    pub base: PathBuf,
    pub settings: PathBuf,
    pub data: PathBuf,
    pub db: PathBuf,
    pub photos: PathBuf,
    pub docs: PathBuf,
    pub logs: PathBuf,
}

impl Paths {
    /// Resolve all paths from the location of the running executable,
    /// never from the current working directory.
    pub fn from_exe(demo: bool) -> anyhow::Result<Paths> {
        let exe = std::env::current_exe()?;
        let base = exe
            .parent()
            .map(Path::to_path_buf)
            .ok_or_else(|| anyhow::anyhow!("executable has no parent folder"))?;
        Ok(Paths::from_base(base, demo))
    }

    /// `demo` switches to a separate database and file folders, so fictional
    /// members never mix with real ones.
    pub fn from_base(base: PathBuf, demo: bool) -> Paths {
        let data = base.join("data");
        let (db_name, photos, docs) = if demo {
            ("demo.db", "photos-demo", "docs-demo")
        } else {
            ("gym.db", "photos", "docs")
        };
        Paths {
            settings: base.join("settings.json"),
            db: data.join(db_name),
            data,
            photos: base.join(photos),
            docs: base.join(docs),
            logs: base.join("logs"),
            base,
        }
    }

    pub fn ensure_dirs(&self) -> std::io::Result<()> {
        for dir in [&self.data, &self.photos, &self.docs, &self.logs] {
            fs::create_dir_all(dir)?;
        }
        Ok(())
    }
}
