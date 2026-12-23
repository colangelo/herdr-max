use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const STAGED_CLIPBOARD_IMAGE_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

pub(crate) struct StagedClipboardImage {
    pub(crate) path: PathBuf,
    pub(crate) paste_text: String,
}

pub(crate) fn stage(
    client_id: u64,
    extension: &str,
    data: &[u8],
) -> io::Result<StagedClipboardImage> {
    stage_in(&staging_dir(), client_id, extension, data)
}

fn stage_in(
    dir: &Path,
    client_id: u64,
    extension: &str,
    data: &[u8],
) -> io::Result<StagedClipboardImage> {
    let extension = sanitize_extension(extension);
    ensure_staging_dir(dir)?;
    cleanup_stale(dir);

    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);

    for attempt in 0..100 {
        let path = dir.join(format!(
            "client-{client_id}-clipboard-{unique}-{attempt}.{extension}"
        ));
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        restrict_file_options(&mut options);
        let mut file = match options.open(&path) {
            Ok(file) => file,
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        };
        file.write_all(data)?;
        return Ok(StagedClipboardImage {
            paste_text: path.to_string_lossy().into_owned(),
            path,
        });
    }

    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "failed to allocate unique clipboard image staging path",
    ))
}

pub(crate) fn remove_files(paths: Vec<PathBuf>) {
    for path in paths {
        let _ = fs::remove_file(path);
    }
}

fn sanitize_extension(extension: &str) -> &'static str {
    if extension.eq_ignore_ascii_case("png") {
        "png"
    } else if extension.eq_ignore_ascii_case("jpg") || extension.eq_ignore_ascii_case("jpeg") {
        "jpg"
    } else if extension.eq_ignore_ascii_case("gif") {
        "gif"
    } else if extension.eq_ignore_ascii_case("webp") {
        "webp"
    } else if extension.eq_ignore_ascii_case("bmp") {
        "bmp"
    } else {
        "png"
    }
}

fn staging_dir() -> PathBuf {
    #[cfg(unix)]
    let user_id = unsafe { libc::geteuid() };
    #[cfg(windows)]
    let user_id = std::process::id();
    std::env::temp_dir().join(format!("herdr-clipboard-images-{user_id}"))
}

fn ensure_staging_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let metadata = fs::metadata(dir)?;
    if !metadata.is_dir() {
        return Err(io::Error::other(format!(
            "clipboard image staging path is not a directory: {}",
            dir.display()
        )));
    }
    restrict_dir_permissions(dir)
}

#[cfg(unix)]
fn restrict_file_options(options: &mut fs::OpenOptions) {
    use std::os::unix::fs::OpenOptionsExt;

    options.mode(0o600);
}

#[cfg(windows)]
fn restrict_file_options(_options: &mut fs::OpenOptions) {}

#[cfg(unix)]
fn restrict_dir_permissions(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
}

#[cfg(windows)]
fn restrict_dir_permissions(_dir: &Path) -> io::Result<()> {
    Ok(())
}

fn cleanup_stale(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        let Ok(modified) = metadata.modified() else {
            continue;
        };
        if modified.elapsed().unwrap_or_default() > STAGED_CLIPBOARD_IMAGE_MAX_AGE {
            let _ = fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "herdr-clipboard-image-test-{name}-{}-{nanos}",
            std::process::id()
        ))
    }

    fn set_age(path: &Path, age: Duration) {
        let file = fs::OpenOptions::new().write(true).open(path).unwrap();
        file.set_modified(SystemTime::now() - age).unwrap();
    }

    #[test]
    fn sanitize_extension_accepts_known_image_extensions() {
        assert_eq!(sanitize_extension("PNG"), "png");
        assert_eq!(sanitize_extension("jpeg"), "jpg");
        assert_eq!(sanitize_extension("webp"), "webp");
        assert_eq!(sanitize_extension("sh"), "png");
    }

    #[test]
    fn staging_writes_the_bytes_under_the_requested_directory() {
        let dir = test_dir("bytes");
        let staged = stage_in(&dir, 7, "jpeg", b"image-bytes").unwrap();
        assert_eq!(staged.path.parent(), Some(dir.as_path()));
        assert_eq!(
            staged.path.extension().and_then(|e| e.to_str()),
            Some("jpg")
        );
        assert_eq!(fs::read(&staged.path).unwrap(), b"image-bytes");
        assert_eq!(staged.paste_text, staged.path.to_string_lossy());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unknown_extension_is_staged_as_png() {
        let dir = test_dir("ext");
        let staged = stage_in(&dir, 1, "exe", b"x").unwrap();
        assert_eq!(
            staged.path.extension().and_then(|e| e.to_str()),
            Some("png")
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn staged_file_is_owner_only_and_the_directory_is_tightened() {
        use std::os::unix::fs::PermissionsExt;

        let dir = test_dir("modes");
        // A directory that already exists with loose permissions must be
        // tightened, not trusted.
        fs::create_dir_all(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();

        let staged = stage_in(&dir, 1, "png", b"secret").unwrap();

        let file_mode = fs::metadata(&staged.path).unwrap().permissions().mode() & 0o777;
        let dir_mode = fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(file_mode, 0o600, "staged clipboard file must be owner-only");
        assert_eq!(dir_mode, 0o700, "staging directory must be owner-only");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn repeated_staging_never_overwrites_an_earlier_image() {
        let dir = test_dir("unique");
        let mut staged = Vec::new();
        for n in 0..20u8 {
            // Same client and extension every time: only the name generation
            // can keep the files apart.
            staged.push((n, stage_in(&dir, 1, "png", &[n]).unwrap()));
        }
        let paths: std::collections::HashSet<_> =
            staged.iter().map(|(_, image)| image.path.clone()).collect();
        assert_eq!(paths.len(), staged.len(), "every staging gets its own path");
        for (n, image) in &staged {
            assert_eq!(fs::read(&image.path).unwrap(), vec![*n]);
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn staging_removes_files_older_than_a_day_and_keeps_fresh_ones() {
        let dir = test_dir("stale");
        let old = stage_in(&dir, 1, "png", b"old").unwrap();
        let fresh = stage_in(&dir, 1, "png", b"fresh").unwrap();
        set_age(
            &old.path,
            STAGED_CLIPBOARD_IMAGE_MAX_AGE + Duration::from_secs(3600),
        );
        set_age(
            &fresh.path,
            STAGED_CLIPBOARD_IMAGE_MAX_AGE - Duration::from_secs(3600),
        );

        // The next staging sweeps the directory.
        let newest = stage_in(&dir, 1, "png", b"newest").unwrap();

        assert!(!old.path.exists(), "a file older than 24 h is removed");
        assert!(fresh.path.exists(), "a file under 24 h old is kept");
        assert!(newest.path.exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
