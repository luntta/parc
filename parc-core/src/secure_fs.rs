use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::error::ParcError;

#[cfg(unix)]
const PRIVATE_FILE_MODE: u32 = 0o600;
#[cfg(unix)]
const PRIVATE_DIR_MODE: u32 = 0o700;

/// Creates `path` and any missing parents owner-only (0700 on Unix) from the
/// start, so none is ever visible with wider permissions, even briefly to a
/// concurrent reader that checks them. A `path` that already existed is
/// narrowed to owner-only too.
pub fn create_private_dir_all(path: &Path) -> Result<(), ParcError> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)?;
    set_private_dir_permissions(path)?;
    Ok(())
}

/// Open a regular file without following its final component. On Unix also
/// prevent a file swapped for a FIFO from blocking the reader.
pub fn open_regular(path: &Path) -> std::io::Result<fs::File> {
    let invalid = || {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("not a regular file: {}", path.display()),
        )
    };
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(invalid());
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(invalid());
    }
    Ok(file)
}

pub fn read_regular(path: impl AsRef<Path>) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut open_regular(path.as_ref())?, &mut bytes)?;
    Ok(bytes)
}

pub fn read_regular_text(path: impl AsRef<Path>) -> std::io::Result<String> {
    let mut text = String::new();
    std::io::Read::read_to_string(&mut open_regular(path.as_ref())?, &mut text)?;
    Ok(text)
}

pub fn prepare_private_file(path: &Path) -> Result<(), ParcError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            reject_symlink_metadata(path, &metadata)?;
            if metadata.is_dir() {
                return Err(ParcError::ValidationError(format!(
                    "refusing to use directory '{}' as a file",
                    path.display()
                )));
            }
            set_private_file_permissions(path)
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => write_private_new(path, []),
        Err(err) => Err(ParcError::Io(err)),
    }
}

pub fn write_private(path: &Path, contents: impl AsRef<[u8]>) -> Result<(), ParcError> {
    reject_existing_symlink(path)?;
    let mut file = private_open_options()
        .create(true)
        .truncate(true)
        .write(true)
        .open(path)?;
    file.write_all(contents.as_ref())?;
    set_private_file_permissions(path)?;
    Ok(())
}

pub fn write_private_new(path: &Path, contents: impl AsRef<[u8]>) -> Result<(), ParcError> {
    reject_existing_symlink(path)?;
    let mut file = private_open_options()
        .create_new(true)
        .write(true)
        .open(path)?;
    file.write_all(contents.as_ref())?;
    set_private_file_permissions(path)?;
    Ok(())
}

/// Replace a file's contents in one step: write a sibling temporary file,
/// then rename it over `path`, so a reader (or a crash) never sees half a file.
pub fn write_private_atomic(path: &Path, contents: impl AsRef<[u8]>) -> Result<(), ParcError> {
    reject_existing_symlink(path)?;
    let name = path.file_name().ok_or_else(|| {
        ParcError::ValidationError(format!("not a file path: {}", path.display()))
    })?;
    let temp = path.with_file_name(format!(
        ".{}.{}.tmp",
        name.to_string_lossy(),
        ulid::Ulid::new()
    ));
    write_private_new(&temp, contents)?;
    if let Err(err) = fs::rename(&temp, path) {
        let _ = fs::remove_file(&temp);
        return Err(ParcError::Io(err));
    }
    Ok(())
}

pub fn write_private_temp(
    prefix: &str,
    suffix: &str,
    contents: impl AsRef<[u8]> + Copy,
) -> Result<PathBuf, ParcError> {
    let dir = std::env::temp_dir();
    for _ in 0..32 {
        let path = dir.join(format!("{}-{}{}", prefix, ulid::Ulid::new(), suffix));
        match write_private_new(&path, contents) {
            Ok(()) => return Ok(path),
            Err(ParcError::Io(err)) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err),
        }
    }

    Err(ParcError::Io(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "failed to create a unique temporary file",
    )))
}

pub fn copy_private_new(source: &Path, dest: &Path) -> Result<u64, ParcError> {
    reject_source_symlink(source)?;
    reject_existing_symlink(dest)?;

    let mut input = fs::File::open(source)?;
    let mut output = private_open_options()
        .create_new(true)
        .write(true)
        .open(dest)?;
    let bytes = std::io::copy(&mut input, &mut output)?;
    set_private_file_permissions(dest)?;
    Ok(bytes)
}

pub fn rename_private_file(source: &Path, dest: &Path) -> Result<(), ParcError> {
    reject_source_symlink(source)?;
    reject_existing_symlink(dest)?;
    fs::rename(source, dest)?;
    set_private_file_permissions(dest)?;
    Ok(())
}

/// Make the attachment private before rename. Once the original has moved
/// no fallible chmod may turn a committed transfer into a reported failure.
pub(crate) fn rename_private_attachment(source: &Path, dest: &Path) -> Result<(), ParcError> {
    let meta = fs::symlink_metadata(source)?;
    if !meta.is_file() {
        return Err(ParcError::ValidationError(
            "attachment is not a regular file".into(),
        ));
    }
    reject_existing_symlink(dest)?;
    set_private_file_permissions(source)?;
    fs::rename(source, dest)?;
    Ok(())
}

/// Remove a regular file, refusing symlinks and directories.
pub fn remove_private_file(path: &Path) -> Result<(), ParcError> {
    let metadata = fs::symlink_metadata(path)?;
    reject_symlink_metadata(path, &metadata)?;
    if !metadata.is_file() {
        return Err(ParcError::ValidationError(format!(
            "refusing to remove non-file '{}'",
            path.display()
        )));
    }
    fs::remove_file(path)?;
    Ok(())
}

/// Recursively remove a directory tree after checking that neither `path` nor
/// any entry inside it is a symlink. Missing paths are a no-op.
pub fn remove_private_dir_all(path: &Path) -> Result<(), ParcError> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(ParcError::Io(e)),
    };
    reject_symlink_metadata(path, &metadata)?;
    if !metadata.is_dir() {
        return Err(ParcError::ValidationError(format!(
            "refusing to remove non-directory '{}'",
            path.display()
        )));
    }
    check_tree_no_symlinks(path)?;
    remove_dir_contents(path)?;
    fs::remove_dir(path)?;
    Ok(())
}

fn check_tree_no_symlinks(dir: &Path) -> Result<(), ParcError> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let child = entry.path();
        let meta = fs::symlink_metadata(&child)?;
        reject_symlink_metadata(&child, &meta)?;
        if meta.is_dir() {
            check_tree_no_symlinks(&child)?;
        }
    }
    Ok(())
}

fn remove_dir_contents(dir: &Path) -> Result<(), ParcError> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let child = entry.path();
        let meta = fs::symlink_metadata(&child)?;
        reject_symlink_metadata(&child, &meta)?;
        if meta.is_dir() {
            remove_dir_contents(&child)?;
            fs::remove_dir(&child)?;
        } else {
            fs::remove_file(&child)?;
        }
    }
    Ok(())
}

/// `base` joined with `parts`, where none of the folders named by `parts` may be a symlink (or
/// anything but a folder). A vault arrives by git, which carries symlinks, so a folder inside it
/// that parc reads or writes must not lead outside it. Folders that don't exist yet are fine:
/// whoever creates them makes real ones. `base` itself is the caller's to trust.
pub fn real_dir(base: &Path, parts: &[&str]) -> Result<PathBuf, ParcError> {
    let mut path = base.to_path_buf();
    for (i, part) in parts.iter().enumerate() {
        path.push(part);
        match fs::symlink_metadata(&path) {
            Ok(metadata) => {
                reject_symlink_metadata(&path, &metadata)?;
                if !metadata.is_dir() {
                    return Err(ParcError::ValidationError(format!(
                        "'{}' is not a folder",
                        path.display()
                    )));
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                path.extend(&parts[i + 1..]);
                return Ok(path);
            }
            Err(err) => return Err(ParcError::Io(err)),
        }
    }
    Ok(path)
}

pub fn set_private_file_permissions(path: &Path) -> Result<(), ParcError> {
    reject_existing_symlink(path)?;
    set_file_mode(path)
}

pub fn set_private_dir_permissions(path: &Path) -> Result<(), ParcError> {
    reject_existing_symlink(path)?;
    set_dir_mode(path)
}

fn reject_source_symlink(path: &Path) -> Result<(), ParcError> {
    let metadata = fs::symlink_metadata(path)?;
    reject_symlink_metadata(path, &metadata)
}

fn reject_existing_symlink(path: &Path) -> Result<(), ParcError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => reject_symlink_metadata(path, &metadata),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(ParcError::Io(err)),
    }
}

fn reject_symlink_metadata(path: &Path, metadata: &fs::Metadata) -> Result<(), ParcError> {
    if metadata.file_type().is_symlink() {
        return Err(ParcError::ValidationError(format!(
            "refusing to follow symlink '{}'",
            path.display()
        )));
    }
    Ok(())
}

fn private_open_options() -> fs::OpenOptions {
    let mut options = fs::OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(PRIVATE_FILE_MODE);
    }
    options
}

#[cfg(unix)]
fn set_file_mode(path: &Path) -> Result<(), ParcError> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(PRIVATE_FILE_MODE))?;
    Ok(())
}

#[cfg(not(unix))]
fn set_file_mode(_path: &Path) -> Result<(), ParcError> {
    Ok(())
}

#[cfg(unix)]
fn set_dir_mode(path: &Path) -> Result<(), ParcError> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(PRIVATE_DIR_MODE))?;
    Ok(())
}

#[cfg(not(unix))]
fn set_dir_mode(_path: &Path) -> Result<(), ParcError> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn mode(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    #[cfg(unix)]
    fn write_private_uses_owner_only_permissions() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("secret.txt");

        write_private(&path, b"secret").unwrap();

        assert_eq!(mode(&path), 0o600);
    }

    #[test]
    #[cfg(unix)]
    fn real_dir_refuses_symlinked_and_non_folder_parts() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::TempDir::new().unwrap();
        let base = tmp.path().join("vault");
        let outside = tmp.path().join("outside");
        fs::create_dir_all(base.join("a")).unwrap();
        fs::create_dir(&outside).unwrap();

        // Missing parts are fine, and come back joined.
        assert_eq!(
            real_dir(&base, &["a", "b", "c"]).unwrap(),
            base.join("a/b/c")
        );
        assert_eq!(real_dir(&base, &["a"]).unwrap(), base.join("a"));

        symlink(&outside, base.join("a").join("b")).unwrap();
        assert!(real_dir(&base, &["a", "b"]).is_err());
        assert!(real_dir(&base, &["a", "b", "c"]).is_err());

        symlink(&outside, base.join("link")).unwrap();
        assert!(real_dir(&base, &["link", "x"]).is_err());

        fs::write(base.join("file"), "").unwrap();
        assert!(real_dir(&base, &["file"]).is_err());
    }

    #[test]
    #[cfg(unix)]
    fn create_private_dir_all_uses_owner_only_permissions() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("vault");

        create_private_dir_all(&path).unwrap();

        assert_eq!(mode(&path), 0o700);
    }
}

#[cfg(all(test, unix))]
mod vault_boundary_tests {
    use crate::{doctor, fragment, history, index, schema, vault};
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn index_and_readers_ignore_linked_files_and_reject_linked_dirs() {
        let tmp = tempfile::tempdir().unwrap();
        let v = tmp.path().join(".parc");
        vault::init_vault(&v).unwrap();
        let id = ulid::Ulid::new().to_string();
        let path = v.join("fragments").join(format!("{id}.md"));
        let outside = tmp.path().join("ordinary.md");
        fs::write(&outside, "external").unwrap();
        symlink(&outside, &path).unwrap();
        assert!(fragment::read_fragment(&v, &id).is_err());
        let (conn, report) = index::open_index_with_report(&v).unwrap();
        assert!(report.is_empty());
        let n: i64 = conn
            .query_row("SELECT count(*) FROM fragment_files", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0);
        symlink(&v, v.join("loop")).unwrap();
        assert!(doctor::check_vault_size(&v).is_empty());
        assert!(history::list_versions(&v, "../invalid").is_err());
        assert!(history::save_snapshot(&v, "../invalid").is_err());
        assert!(schema::load_template(&v, "../fragments/file").is_none());
        fs::write(v.join("schemas/bad.yml"), "name: ../invalid\nfields: []\n").unwrap();
        assert!(schema::load_schemas(&v).is_err());
        fs::rename(v.join("fragments"), tmp.path().join("old")).unwrap();
        symlink(tmp.path().join("old"), v.join("fragments")).unwrap();
        assert!(fragment::list_fragment_ids(&v).is_err());
        assert!(index::open_index(&v).is_err());
    }
}

#[cfg(all(test, unix))]
mod private_dir_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn every_folder_made_is_owner_only_from_the_start() {
        let tmp = tempfile::TempDir::new().unwrap();
        let deep = tmp.path().join("a/b/c");
        create_private_dir_all(&deep).unwrap();
        for dir in ["a", "a/b", "a/b/c"] {
            let mode = fs::metadata(tmp.path().join(dir))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o700, "{dir}");
        }
        // Many at once, as two processes approving vaults might: none sees
        // another's folder with wider permissions than owner-only.
        let shared = tmp.path().join("shared/store");
        let threads: Vec<_> = (0..16)
            .map(|_| {
                let shared = shared.clone();
                std::thread::spawn(move || {
                    create_private_dir_all(&shared).unwrap();
                    fs::metadata(&shared).unwrap().permissions().mode() & 0o077
                })
            })
            .collect();
        assert!(threads.into_iter().all(|t| t.join().unwrap() == 0));
    }
}
