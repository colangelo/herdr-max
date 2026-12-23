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
/// Uses the platform's rename that refuses to replace; on a filesystem
/// without one, a hard link; on one with neither (some network shares), a
/// copy into a file created only if the name is free. None of them ever
/// replaces `destination`.
#[cfg(not(windows))]
pub(crate) fn publish_file(source: &Path, destination: &Path) -> std::io::Result<()> {
    use std::io::ErrorKind;
    match super::rename_no_replace(source, destination) {
        Err(err) if err.kind() == ErrorKind::Unsupported => {}
        done => return done,
    }
    match super::unix_common::link_no_replace(source, destination) {
        Err(err) if err.kind() == ErrorKind::Unsupported => {}
        done => return done,
    }
    super::unix_common::copy_no_replace(source, destination)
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

    // The fallbacks for storage without a no-replace rename publish the same
    // way: the free name gets the data, a taken name is never replaced.
    #[cfg(unix)]
    #[test]
    fn the_unix_fallbacks_never_replace_a_name() {
        type Publish = fn(&std::path::Path, &std::path::Path) -> std::io::Result<()>;
        let fallbacks: [(&str, Publish); 2] = [
            ("link", crate::platform::unix_common::link_no_replace),
            ("copy", crate::platform::unix_common::copy_no_replace),
        ];
        for (name, publish) in fallbacks {
            let dir = scratch(&format!("fallback-{name}"));
            let source = dir.join("copy.pending");
            let free = dir.join("free");
            let taken = dir.join("taken");
            std::fs::write(&source, b"new").expect("write source");
            std::fs::write(&taken, b"older copy").expect("write taken");

            let err = publish(&source, &taken).expect_err("a taken name is refused");
            assert_eq!(
                err.kind(),
                std::io::ErrorKind::AlreadyExists,
                "{name}: {err}"
            );
            assert_eq!(
                std::fs::read(&taken).expect("read"),
                b"older copy",
                "{name}"
            );
            assert_eq!(std::fs::read(&source).expect("read"), b"new", "{name}");

            publish(&source, &free).expect("a free name is published");
            assert!(!source.exists(), "{name}: the pending file is gone");
            assert_eq!(std::fs::read(&free).expect("read"), b"new", "{name}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}
