//! Each running instance works in its own folder under the shared temp root and holds a lock
//! on it for as long as it lives. The system drops the lock when the process ends, however it
//! ends, so a folder that can be locked belongs to nobody and is removed at the next start.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;
use uuid::Uuid;

const LOCK: &str = ".lock";
const INSTANCE: &str = "instance-";
/// Versions before per-instance folders wrote jobs straight into the root. One of them may
/// still be running and cannot be asked, so only old entries are removed.
const UNLOCKED_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

pub struct InstanceDir {
    pub path: PathBuf,
    _lock: File,
}

/// Removes what dead instances left in `root` and creates a locked folder for this one.
pub fn claim(root: &Path) -> io::Result<InstanceDir> {
    fs::create_dir_all(root)?;
    // Held until return, so no other instance sees our folder before its lock is taken.
    let guard = File::create(root.join(LOCK))?;
    guard.lock()?;

    for entry in fs::read_dir(root)?.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let stale = if name.starts_with(INSTANCE) {
            is_abandoned(&path)
        } else {
            (name.starts_with("job-") || name.starts_with("pdf-")) && is_old(&path)
        };
        if stale {
            if let Err(err) = fs::remove_dir_all(&path) {
                tracing::warn!("Could not clean stale temp dir {}: {}", path.display(), err);
            }
        }
    }

    let path = root.join(format!("{INSTANCE}{}", Uuid::new_v4()));
    fs::create_dir(&path)?;
    let lock = File::create(path.join(LOCK))?;
    lock.lock()?;
    Ok(InstanceDir { path, _lock: lock })
}

fn is_abandoned(dir: &Path) -> bool {
    match File::open(dir.join(LOCK)) {
        Ok(file) => file.try_lock().is_ok(),
        // The instance died between creating the folder and the lock file.
        Err(err) => err.kind() == io::ErrorKind::NotFound,
    }
}

fn is_old(path: &Path) -> bool {
    fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|modified| modified.elapsed().ok())
        .is_some_and(|age| age > UNLOCKED_MAX_AGE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    fn root() -> PathBuf {
        std::env::temp_dir().join(format!("distilla-claim-{}", Uuid::new_v4()))
    }

    #[test]
    fn a_second_instance_leaves_the_first_alone() {
        let root = root();
        let first = claim(&root).unwrap();
        fs::write(first.path.join("upload"), "x").unwrap();

        let second = claim(&root).unwrap();
        assert_ne!(first.path, second.path);
        // What a stopping instance does.
        fs::remove_dir_all(&second.path).unwrap();
        assert!(first.path.join("upload").exists());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn leftovers_of_dead_instances_are_removed() {
        let root = root();
        let crashed = claim(&root).unwrap();
        let dead = crashed.path.clone();
        drop(crashed); // the lock goes, the folder stays
        let unfinished = root.join(format!("{INSTANCE}unfinished"));
        let (old_job, new_job) = (root.join("job-old"), root.join("job-new"));
        let unrelated = root.join("notes");
        for dir in [&unfinished, &old_job, &new_job, &unrelated] {
            fs::create_dir(dir).unwrap();
        }
        let long_ago = SystemTime::now() - UNLOCKED_MAX_AGE * 2;
        for dir in [&old_job, &unrelated] {
            File::open(dir).unwrap().set_modified(long_ago).unwrap();
        }

        claim(&root).unwrap();
        assert!(!dead.exists() && !unfinished.exists() && !old_job.exists());
        assert!(new_job.exists() && unrelated.exists());
        fs::remove_dir_all(&root).unwrap();
    }
}
