//! Replaces small settings files so that a crash or a full disk never leaves a cut-off one.

use std::{
    fs::{self, File},
    io::{self, Write},
    path::Path,
};

/// Writes `bytes` to a new file beside `path` and renames it to `path`, creating the folder when needed.
///
/// After an error the old file is still there, whole. A link stays, and the file it points to is replaced.
pub(crate) fn replace_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let path = &fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.tmp", uuid::Uuid::new_v4()));
    let staged = path.with_file_name(name);
    let replaced = write_synced(&staged, bytes).and_then(|()| fs::rename(&staged, path));
    if replaced.is_err() {
        let _ = fs::remove_file(&staged);
        return replaced;
    }
    // Keeps the rename across a power loss. The file is replaced already, so a failure here is no failed save.
    #[cfg(unix)]
    if let Some(folder) = path.parent() {
        let _ = File::open(folder).and_then(|folder| folder.sync_all());
    }
    Ok(())
}

/// Writes one file and syncs it, so that it is complete before it gets the name of the old one.
fn write_synced(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = File::create(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Returns a folder of its own for one test.
    fn folder() -> std::path::PathBuf {
        std::env::temp_dir().join(format!("bottie-atomic-file-{}", uuid::Uuid::new_v4()))
    }

    /// Lists the names in a folder, in alphabetical order.
    fn names(folder: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn the_old_file_is_replaced_and_never_written_into() {
        let folder = folder();
        let path = folder.join("providers.json");
        replace_file(&path, b"first").unwrap();
        // A second name for the old file shows what happens to its bytes. A write into the file
        // would change them, and a crash in the middle of that write would leave a cut-off file.
        let old = folder.join("old.json");
        fs::hard_link(&path, &old).unwrap();

        replace_file(&path, b"second").unwrap();

        assert_eq!(fs::read(&path).unwrap(), b"second");
        assert_eq!(fs::read(&old).unwrap(), b"first");
        assert_eq!(names(&folder), ["old.json", "providers.json"]);
        fs::remove_dir_all(folder).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_link_stays_a_link_to_the_replaced_file() {
        let folder = folder();
        let target = folder.join("dotfiles").join("providers.json");
        replace_file(&target, b"first").unwrap();
        let link = folder.join("providers.json");
        std::os::unix::fs::symlink(&target, &link).unwrap();

        replace_file(&link, b"second").unwrap();

        assert_eq!(fs::read(&target).unwrap(), b"second");
        assert!(link.is_symlink());
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_failed_replacement_leaves_no_copy_behind() {
        let folder = folder();
        // A folder in the place of the file cannot be replaced by a file.
        let path = folder.join("providers.json");
        fs::create_dir_all(&path).unwrap();

        assert!(replace_file(&path, b"new").is_err());

        assert_eq!(names(&folder), ["providers.json"]);
        fs::remove_dir_all(folder).unwrap();
    }
}
