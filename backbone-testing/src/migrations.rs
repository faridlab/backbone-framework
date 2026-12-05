//! Reads a module's migration files in the order they must run, and fingerprints them.

use std::path::{Path, PathBuf};

use std::fmt::Write as _;

use sha2::{Digest, Sha256};

use crate::HarnessError;

/// One migration file, read into memory.
pub(crate) struct MigrationFile {
    pub(crate) path: PathBuf,
    pub(crate) sql: String,
}

/// The migrations of every source directory, in run order, with their fingerprint.
pub(crate) struct MigrationSet {
    pub(crate) files: Vec<MigrationFile>,
    /// Hex SHA-256 over every file name and body, in run order.
    pub(crate) fingerprint: String,
}

/// Reads every forward migration of `dirs`: directory by directory in the order given (so a
/// sibling module the module depends on is listed first), and inside one directory by file
/// name, which starts with the migration version.
///
/// Forward migrations are `*.up.sql` and plain `*.sql`; `*.down.sql` and subdirectories (such as
/// `manual/`) are skipped, matching what `metaphor migration run` applies.
pub(crate) fn read(dirs: &[PathBuf]) -> Result<MigrationSet, HarnessError> {
    let mut files = Vec::new();
    let mut hasher = Sha256::new();
    for dir in dirs {
        let mut paths = list_forward(dir)?;
        paths.sort();
        for path in paths {
            let sql =
                std::fs::read_to_string(&path).map_err(|source| HarnessError::ReadMigrations {
                    path: path.clone(),
                    source,
                })?;
            hasher.update(
                path.file_name()
                    .map(std::ffi::OsStr::as_encoded_bytes)
                    .unwrap_or_default(),
            );
            hasher.update([0]);
            hasher.update(sql.as_bytes());
            hasher.update([0]);
            files.push(MigrationFile { path, sql });
        }
    }
    if files.is_empty() {
        return Err(HarnessError::NoMigrations(dirs.to_vec()));
    }
    let fingerprint = hasher.finalize().iter().fold(String::new(), |mut hex, b| {
        // Writing to a String never fails.
        let _infallible = write!(hex, "{b:02x}");
        hex
    });
    Ok(MigrationSet { files, fingerprint })
}

fn list_forward(dir: &Path) -> Result<Vec<PathBuf>, HarnessError> {
    let io_err = |source| HarnessError::ReadMigrations {
        path: dir.to_path_buf(),
        source,
    };
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(io_err)? {
        let path = entry.map_err(io_err)?.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if path.is_file()
            && Path::new(name).extension().is_some_and(|e| e == "sql")
            && !name.ends_with(".down.sql")
        {
            out.push(path);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, name: &str, body: &str) {
        std::fs::write(dir.join(name), body).expect("write fixture");
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("bbt-mig-{tag}-{}", std::process::id()));
        let _ignored_if_absent = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("manual")).expect("create fixture dir");
        dir
    }

    #[test]
    fn reads_forward_files_in_version_order_and_skips_down_and_subdirs() {
        let dir = scratch("order");
        write(&dir, "2_b.up.sql", "select 2;");
        write(&dir, "1_a.up.sql", "select 1;");
        write(&dir, "1_a.down.sql", "select -1;");
        write(&dir, "3_plain.sql", "select 3;");
        write(&dir, "README.md", "not sql");
        write(&dir.join("manual"), "9_manual.sql", "select 9;");

        let set = read(std::slice::from_ref(&dir)).expect("read");
        let names: Vec<_> = set
            .files
            .iter()
            .filter_map(|f| f.path.file_name()?.to_str().map(str::to_owned))
            .collect();
        assert_eq!(names, ["1_a.up.sql", "2_b.up.sql", "3_plain.sql"]);
        std::fs::remove_dir_all(dir).expect("clean fixture");
    }

    #[test]
    fn fingerprint_changes_when_a_migration_changes() {
        let dir = scratch("fp");
        write(&dir, "1_a.up.sql", "select 1;");
        let before = read(std::slice::from_ref(&dir)).expect("read").fingerprint;
        assert_eq!(
            before,
            read(std::slice::from_ref(&dir)).expect("read").fingerprint
        );
        write(&dir, "1_a.up.sql", "select 2;");
        assert_ne!(
            before,
            read(std::slice::from_ref(&dir)).expect("read").fingerprint
        );
        std::fs::remove_dir_all(dir).expect("clean fixture");
    }

    #[test]
    fn an_empty_directory_is_an_error_not_an_empty_template() {
        let dir = scratch("empty");
        assert!(matches!(
            read(std::slice::from_ref(&dir)),
            Err(HarnessError::NoMigrations(_))
        ));
        std::fs::remove_dir_all(dir).expect("clean fixture");
    }
}
