use std::path::Path;

#[cfg(not(windows))]
pub(crate) fn create_private_state_file(path: &Path) -> std::io::Result<std::fs::File> {
    super::create_remote_ssh_config_file(path)
}

#[cfg(windows)]
pub(crate) fn create_private_state_file(path: &Path) -> std::io::Result<std::fs::File> {
    super::windows::create_remote_ssh_config_file(path)
}

#[cfg(not(windows))]
pub(crate) fn replace_file(source: &Path, destination: &Path) -> std::io::Result<()> {
    std::fs::rename(source, destination)
}

#[cfg(windows)]
pub(crate) fn replace_file(source: &Path, destination: &Path) -> std::io::Result<()> {
    super::windows::replace_file(source, destination)
}

/// Moves `source` to `destination` unless a file is already there; an error
/// of kind `AlreadyExists` means `destination` was kept and `source` is still
/// in place. Unix callers sync the parent directory afterwards.
///
/// Uses the platform's rename that refuses to replace. On a filesystem
/// without one it publishes a hard link and removes `source`, and on one
/// with neither (some network shares) it checks for `destination` right
/// before an ordinary rename, the only step left with a window.
#[cfg(not(windows))]
pub(crate) fn publish_file(source: &Path, destination: &Path) -> std::io::Result<()> {
    use std::io::ErrorKind;
    match super::rename_no_replace(source, destination) {
        Err(err) if err.kind() == ErrorKind::Unsupported => {}
        done => return done,
    }
    match std::fs::hard_link(source, destination) {
        Ok(()) => return std::fs::remove_file(source),
        Err(err) if !hard_link_unsupported(&err) => return Err(err),
        Err(_) => {}
    }
    if std::fs::symlink_metadata(destination).is_ok() {
        return Err(std::io::Error::new(
            ErrorKind::AlreadyExists,
            "destination already exists",
        ));
    }
    std::fs::rename(source, destination)
}

#[cfg(not(windows))]
fn hard_link_unsupported(err: &std::io::Error) -> bool {
    // ENOTSUP and EOPNOTSUPP are one value on Linux and two on macOS.
    err.kind() == std::io::ErrorKind::Unsupported
        || err
            .raw_os_error()
            .is_some_and(|code| [libc::EPERM, libc::ENOTSUP, libc::EOPNOTSUPP].contains(&code))
}

#[cfg(windows)]
pub(crate) fn publish_file(source: &Path, destination: &Path) -> std::io::Result<()> {
    super::windows::publish_file(source, destination)
}

#[cfg(not(windows))]
pub(crate) fn sync_parent_directory(path: &Path) -> std::io::Result<()> {
    std::fs::File::open(path)?.sync_all()
}

#[cfg(windows)]
pub(crate) fn sync_parent_directory(_path: &Path) -> std::io::Result<()> {
    // replace_file uses MOVEFILE_WRITE_THROUGH on Windows.
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::publish_file;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("herdr-publish-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch directory");
        dir
    }

    #[test]
    fn publish_file_moves_to_a_free_name() {
        let dir = scratch("free");
        let source = dir.join("copy.pending");
        let destination = dir.join("copy");
        std::fs::write(&source, b"saved").expect("write source");

        publish_file(&source, &destination).expect("published");

        assert!(!source.exists(), "the pending file is moved, not copied");
        assert_eq!(std::fs::read(&destination).expect("read"), b"saved");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // Fork issue 417: a recovery copy that appeared under the name first is
    // never replaced, and the pending file stays for the caller to clean up.
    #[test]
    fn publish_file_keeps_a_name_that_exists() {
        let dir = scratch("taken");
        let source = dir.join("copy.pending");
        let destination = dir.join("copy");
        std::fs::write(&source, b"new").expect("write source");
        std::fs::write(&destination, b"older copy").expect("write destination");

        let err = publish_file(&source, &destination).expect_err("refused");

        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists, "{err}");
        assert_eq!(std::fs::read(&destination).expect("read"), b"older copy");
        assert_eq!(std::fs::read(&source).expect("read"), b"new");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
