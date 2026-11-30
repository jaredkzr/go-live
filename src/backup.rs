//! A daily snapshot of the database in `backups/` next to it, keeping the
//! newest few. `VACUUM INTO` writes a consistent copy while the server runs.

use std::path::{Path, PathBuf};

use chrono::Local;

use crate::db::Db;

fn dir(db: &Path) -> PathBuf {
    db.parent().unwrap_or(Path::new(".")).join("backups")
}

/// Writes today's snapshot unless it exists, then deletes all but the newest
/// `keep`. Returns the new snapshot's path, if one was written.
pub fn run(db: &Db, keep: usize) -> Result<Option<PathBuf>, String> {
    let dir = dir(db.path());
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = dir.join(format!("golive-{}.db", Local::now().format("%Y-%m-%d")));
    let mut written = None;
    if !path.exists() {
        let tmp = path.with_extension("db.tmp");
        let _ = std::fs::remove_file(&tmp);
        db.read().and_then(|s| s.backup_to(&tmp)).map_err(|e| format!("backup: {e}"))?;
        std::fs::rename(&tmp, &path).map_err(|e| format!("{}: {e}", path.display()))?;
        written = Some(path);
    }
    let mut snapshots: Vec<PathBuf> = std::fs::read_dir(&dir)
        .map_err(|e| e.to_string())?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("golive-") && n.ends_with(".db"))
        })
        .collect();
    // Dated names sort oldest first.
    snapshots.sort();
    let excess = snapshots.len().saturating_sub(keep.max(1));
    for old in &snapshots[..excess] {
        let _ = std::fs::remove_file(old);
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::tests::{reading, temp_db};

    #[test]
    fn writes_one_snapshot_a_day_and_prunes() {
        let t = temp_db();
        t.db.write().insert(&reading(0, 1, 600.0)).unwrap();
        let dir = dir(t.db.path());
        std::fs::create_dir_all(&dir).unwrap();
        for d in ["golive-2020-01-01.db", "golive-2020-01-02.db"] {
            std::fs::write(dir.join(d), b"").unwrap();
        }
        let path = run(&t.db, 2).unwrap().unwrap();
        assert_eq!(crate::db::Store::open_read(&path).unwrap().count().unwrap(), 1);
        assert_eq!(run(&t.db, 2).unwrap(), None);
        let mut left: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        left.sort();
        assert_eq!(left.len(), 2);
        assert_eq!(left[0], "golive-2020-01-02.db");
    }
}
