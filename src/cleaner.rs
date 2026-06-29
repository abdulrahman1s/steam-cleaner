use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use walkdir::WalkDir;

use crate::manifest::normalize_manifest_path;

#[derive(Debug, Clone)]
pub struct DeleteCandidate {
    pub path: PathBuf,
    pub relative: String,
    pub bytes: u64,
}

#[derive(Debug)]
pub struct CleanupPlan {
    pub files: Vec<DeleteCandidate>,
    pub empty_dirs: Vec<DeleteCandidate>,
    pub bytes: u64,
}

#[derive(Debug)]
pub struct CleanupReport {
    pub deleted_files: Vec<DeleteCandidate>,
    pub deleted_dirs: Vec<DeleteCandidate>,
    pub skipped_dirs: Vec<DeleteCandidate>,
    pub bytes: u64,
}

pub fn build_plan(game_dir: &Path, allowed: &BTreeSet<String>) -> Result<CleanupPlan> {
    let mut files = Vec::new();
    let mut empty_dirs = Vec::new();

    for entry in WalkDir::new(game_dir)
        .follow_links(false)
        .sort_by_file_name()
        .into_iter()
    {
        let entry = entry?;
        if entry.depth() == 0 {
            continue;
        }

        let relative = relative_key(game_dir, entry.path())?;
        let file_type = entry.file_type();

        if file_type.is_file() || file_type.is_symlink() {
            if !allowed.contains(&relative) {
                let bytes = fs::symlink_metadata(entry.path())
                    .with_context(|| format!("failed to stat {}", entry.path().display()))?
                    .len();
                files.push(DeleteCandidate {
                    path: entry.path().to_path_buf(),
                    relative,
                    bytes,
                });
            }
        } else if file_type.is_dir()
            && !allowed.contains(&relative)
            && !has_allowed_child(allowed, &relative)
        {
            empty_dirs.push(DeleteCandidate {
                path: entry.path().to_path_buf(),
                relative,
                bytes: 0,
            });
        }
    }

    empty_dirs.sort_by(|left, right| {
        right
            .relative
            .matches('/')
            .count()
            .cmp(&left.relative.matches('/').count())
            .then(right.relative.cmp(&left.relative))
    });

    let bytes = files.iter().map(|file| file.bytes).sum();
    Ok(CleanupPlan {
        files,
        empty_dirs,
        bytes,
    })
}

pub fn execute_plan(plan: &CleanupPlan) -> Result<CleanupReport> {
    let mut deleted_files = Vec::new();
    let mut deleted_dirs = Vec::new();
    let mut skipped_dirs = Vec::new();
    let mut bytes = 0;

    for file in &plan.files {
        fs::remove_file(&file.path)
            .with_context(|| format!("failed to delete {}", file.path.display()))?;
        bytes += file.bytes;
        deleted_files.push(file.clone());
    }

    for dir in &plan.empty_dirs {
        match fs::remove_dir(&dir.path) {
            Ok(()) => deleted_dirs.push(dir.clone()),
            Err(error) if error.kind() == std::io::ErrorKind::DirectoryNotEmpty => {
                skipped_dirs.push(dir.clone());
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("failed to remove directory {}", dir.path.display()));
            }
        }
    }

    Ok(CleanupReport {
        deleted_files,
        deleted_dirs,
        skipped_dirs,
        bytes,
    })
}

fn relative_key(root: &Path, path: &Path) -> Result<String> {
    let relative = path
        .strip_prefix(root)
        .with_context(|| format!("{} is not under {}", path.display(), root.display()))?;
    normalize_manifest_path(&relative.to_string_lossy())
}

fn has_allowed_child(allowed: &BTreeSet<String>, relative: &str) -> bool {
    let prefix = format!("{relative}/");
    allowed
        .range(prefix.clone()..)
        .next()
        .is_some_and(|path| path.starts_with(&prefix))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::fs;

    use tempfile::tempdir;

    use super::build_plan;

    #[test]
    fn plans_files_not_in_allow_list() {
        let temp = tempdir().unwrap();
        fs::create_dir_all(temp.path().join("bin")).unwrap();
        fs::write(temp.path().join("bin/game.exe"), b"ok").unwrap();
        fs::write(temp.path().join("bin/mod.dll"), b"mod").unwrap();

        let allowed = BTreeSet::from(["bin/game.exe".to_owned()]);
        let plan = build_plan(temp.path(), &allowed).unwrap();

        assert_eq!(plan.files.len(), 1);
        assert_eq!(plan.files[0].relative, "bin/mod.dll");
        assert_eq!(plan.bytes, 3);
    }
}
