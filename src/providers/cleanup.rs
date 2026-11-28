//! Snapshot and cleanup of ephemeral provider session files created during probes.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

/// Maximum directory depth to snapshot/clean (covers e.g. `YYYY/MM/DD/rollout-*.jsonl`).
const MAX_DEPTH: usize = 4;

/// Records existing files and subdirectories up to [`MAX_DEPTH`] before a probe runs,
/// so newly created ephemeral artifacts can be removed afterward.
#[derive(Debug, Clone)]
pub struct SessionSnapshot {
    dirs: Vec<PathBuf>,
    existing: HashSet<PathBuf>,
}

impl SessionSnapshot {
    /// Captures existing entries up to [`MAX_DEPTH`] inside each directory in `dirs`.
    /// Missing or unreadable directories are ignored.
    #[must_use]
    pub fn capture(dirs: &[PathBuf]) -> Self {
        let mut existing = HashSet::new();
        for dir in dirs {
            capture_recursive(dir, 1, &mut existing);
        }

        Self {
            dirs: dirs.to_vec(),
            existing,
        }
    }

    /// Removes any files or directories (deepest entries first) that were not
    /// present when [`SessionSnapshot::capture`] ran, returning removed paths.
    pub fn cleanup_new(&self) -> Vec<PathBuf> {
        let mut removed = Vec::new();
        for dir in &self.dirs {
            cleanup_recursive(dir, 1, &self.existing, &mut removed);
        }
        removed
    }
}

fn capture_recursive(dir: &Path, depth: usize, existing: &mut HashSet<PathBuf>) {
    if depth > MAX_DEPTH {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        existing.insert(path.clone());
        if depth < MAX_DEPTH && is_real_dir(&path) {
            capture_recursive(&path, depth + 1, existing);
        }
    }
}

fn cleanup_recursive(
    dir: &Path,
    depth: usize,
    existing: &HashSet<PathBuf>,
    removed: &mut Vec<PathBuf>,
) {
    if depth > MAX_DEPTH {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if depth < MAX_DEPTH && is_real_dir(&path) {
            cleanup_recursive(&path, depth + 1, existing, removed);
        }
        if !existing.contains(&path) && remove_path(&path) {
            removed.push(path);
        }
    }
}

fn is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|meta| meta.is_dir())
        .unwrap_or(false)
}

fn remove_path(path: &Path) -> bool {
    if is_real_dir(path) {
        fs::remove_dir_all(path).is_ok()
    } else {
        fs::remove_file(path).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn cleanup_removes_only_new_depth1_and_depth2_entries() {
        let root = tempdir().expect("create tempdir");
        let existing_file = root.path().join("keep.txt");
        let existing_dir = root.path().join("keep_dir");
        let existing_nested = existing_dir.join("keep_nested.txt");
        let missing_dir = root.path().join("does_not_exist");

        fs::write(&existing_file, b"old").unwrap();
        fs::create_dir_all(&existing_dir).unwrap();
        fs::write(&existing_nested, b"old nested").unwrap();

        let snapshot = SessionSnapshot::capture(&[root.path().to_path_buf(), missing_dir]);

        let new_file = root.path().join("new.txt");
        let new_in_existing_dir = existing_dir.join("new_nested.txt");
        let new_dir = root.path().join("new_dir");
        let new_in_new_dir = new_dir.join("ephemeral.json");
        let depth4_dir = existing_dir.join("2026").join("11");
        let depth4_file = depth4_dir.join("rollout-test.jsonl");

        fs::write(&new_file, b"new").unwrap();
        fs::write(&new_in_existing_dir, b"new nested").unwrap();
        fs::create_dir_all(&new_dir).unwrap();
        fs::write(&new_in_new_dir, b"ephemeral").unwrap();
        fs::create_dir_all(&depth4_dir).unwrap();
        fs::write(&depth4_file, b"{}").unwrap();

        let removed = snapshot.cleanup_new();

        assert!(existing_file.exists(), "existing file should remain");
        assert!(existing_dir.exists(), "existing dir should remain");
        assert!(existing_nested.exists(), "existing nested should remain");

        assert!(!new_file.exists(), "new file should be removed");
        assert!(
            !new_in_existing_dir.exists(),
            "new file in existing dir should be removed"
        );
        assert!(
            !new_in_new_dir.exists(),
            "new nested file should be removed"
        );
        assert!(!new_dir.exists(), "new dir should be removed");
        assert!(!depth4_file.exists(), "depth-4 file should be removed");
        assert!(!depth4_dir.exists(), "depth-4 dir should be removed");

        assert!(removed.contains(&new_file));
        assert!(removed.contains(&new_in_existing_dir));
        assert!(removed.contains(&new_in_new_dir));
        assert!(removed.contains(&new_dir));
        assert!(removed.contains(&depth4_file));
    }
}
