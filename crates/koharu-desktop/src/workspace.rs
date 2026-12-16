//! A workspace: a folder whose `.khr` project files are a series' chapters.

use std::{
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use anyhow::{Context as _, Result, bail, ensure};
use koharu_scene::{EXTENSION, Session};
use sanitize_filename::OptionsForCheck;
use serde::Serialize;
use specta::Type;

use crate::library::{self, preferred};

/// A folder of chapter projects: the `.khr` files directly inside it.
#[derive(Clone)]
pub struct Workspace {
    root: PathBuf,
}

/// A chapter in a workspace: its project name, the file stem.
#[derive(Clone, Debug, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceChapter {
    pub name: String,
    /// The file's modification time, in seconds since the Unix epoch.
    pub modified: Option<u64>,
}

impl Workspace {
    pub fn new(root: PathBuf) -> Result<Self> {
        let metadata = fs_err::metadata(&root)?;
        ensure!(metadata.is_dir(), "{} is not a folder", root.display());
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn name(&self) -> String {
        self.root
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// The chapters, in natural order by name.
    pub fn chapters(&self) -> Result<Vec<WorkspaceChapter>> {
        let mut chapters = Vec::new();
        for entry in fs_err::read_dir(&self.root)? {
            let entry = entry?;
            if !entry.file_type()?.is_file() {
                continue;
            }
            let path = entry.path();
            if !path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case(EXTENSION))
            {
                continue;
            }
            let Some(name) = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .map(str::to_owned)
            else {
                continue;
            };
            let modified = entry
                .metadata()
                .ok()
                .and_then(|metadata| metadata.modified().ok())
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|duration| duration.as_secs());
            chapters.push(WorkspaceChapter { name, modified });
        }
        chapters.sort_by(|a, b| alphanumeric_sort::compare_str(&a.name, &b.name));
        Ok(chapters)
    }

    pub fn create_chapter(&self, name: &str) -> Result<Session> {
        let path = self.chapter_path(name)?;
        if path.exists() {
            bail!("a chapter named {name:?} already exists");
        }
        Session::create(&path, preferred()?)
            .with_context(|| format!("failed to create {}", path.display()))
    }

    pub fn open_chapter(&self, name: &str) -> Result<Session> {
        let path = self.chapter_path(name)?;
        ensure!(path.is_file(), "chapter {name:?} doesn't exist");
        library::load(&path)
    }

    pub fn remove_chapter(&self, name: &str) -> Result<()> {
        let path = self.chapter_path(name)?;
        Session::remove(&path).with_context(|| format!("failed to delete {}", path.display()))
    }

    /// A chapter's file, for a name that is a file name on every platform.
    pub(crate) fn chapter_path(&self, name: &str) -> Result<PathBuf> {
        ensure!(!name.trim().is_empty(), "a chapter name can't be empty");
        let options = OptionsForCheck {
            windows: true,
            truncate: true,
        };
        ensure!(
            sanitize_filename::is_sanitized_with_options(name, options),
            "{name:?} can't be a file name"
        );
        let path = self.root.join(format!("{name}.{EXTENSION}"));
        ensure!(
            path.parent() == Some(self.root.as_path()),
            "{name:?} isn't a chapter in this workspace"
        );
        Ok(path)
    }
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        sync::atomic::{AtomicU64, Ordering},
    };

    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "koharu-workspace-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn chapters_are_natural_sorted_khr_files_in_root() {
        let dir = TempDir::new();
        for name in [
            "10 Title.khr",
            "02 Title.khr",
            "1 Title.khr",
            "cover.png",
            "notes.txt",
        ] {
            fs::write(dir.0.join(name), b"").unwrap();
        }
        fs::create_dir(dir.0.join("folder.khr")).unwrap();
        fs::create_dir(dir.0.join("nested")).unwrap();
        fs::write(dir.0.join("nested").join("99 Nested.khr"), b"").unwrap();

        let workspace = Workspace::new(dir.0.clone()).unwrap();
        let names: Vec<_> = workspace
            .chapters()
            .unwrap()
            .into_iter()
            .map(|chapter| chapter.name)
            .collect();
        assert_eq!(names, ["1 Title", "02 Title", "10 Title"]);
    }

    #[test]
    fn chapter_names_reject_separators_and_empty_names() {
        let dir = TempDir::new();
        let workspace = Workspace::new(dir.0.clone()).unwrap();
        for name in ["", "   ", "a/b", "a\\b", "../escape", "a:b", "a*b"] {
            assert!(workspace.chapter_path(name).is_err(), "{name:?} was accepted");
        }
        let path = workspace.chapter_path("01 Chapter").unwrap();
        assert_eq!(path, dir.0.join("01 Chapter.khr"));
    }
}
