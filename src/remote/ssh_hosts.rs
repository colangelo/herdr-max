//! The host names a person wrote in the SSH config, to choose one from. OpenSSH
//! itself reads the file for a connection; this only offers names.

use std::path::{Path, PathBuf};

const MAX_FILES: usize = 32;
const MAX_FILE_BYTES: u64 = 256 * 1024;
const MAX_HOSTS: usize = 512;

/// The names of this user's config, in its order.
pub(crate) fn configured_ssh_hosts() -> Vec<String> {
    let config = crate::platform::remote_ssh_config_paths().user_config;
    config.map_or_else(Vec::new, |config| hosts_in(&config))
}

/// The names of the `Host` lines of `config` and of the files it includes. A pattern
/// is no name.
fn hosts_in(config: &Path) -> Vec<String> {
    let folder = config.parent().unwrap_or(Path::new("."));
    let mut hosts = Vec::new();
    let mut files = vec![config.to_owned()];
    let mut at = 0;
    while let Some(file) = files.get(at).cloned() {
        at += 1;
        let Some(text) = read(&file) else {
            continue;
        };
        // An included file is read where its line is.
        let mut included = at;
        for (keyword, words) in text.lines().filter_map(words_of) {
            if keyword.eq_ignore_ascii_case("host") {
                for word in words {
                    let name = !word.starts_with(['!', '-']) && !word.contains(['*', '?', '%']);
                    if name && !hosts.contains(&word) && hosts.len() < MAX_HOSTS {
                        hosts.push(word);
                    }
                }
            } else if keyword.eq_ignore_ascii_case("include") {
                for path in words.iter().flat_map(|word| matching(word, folder)) {
                    if files.len() < MAX_FILES && !files.contains(&path) {
                        files.insert(included, path);
                        included += 1;
                    }
                }
            }
        }
    }
    hosts
}

fn read(path: &Path) -> Option<String> {
    use std::io::Read as _;
    // A pipe or a device under this name must not hold the reader.
    if !std::fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    let file = std::fs::File::open(path).ok()?;
    file.take(MAX_FILE_BYTES).read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// `Host a "b"` and `Host=a`, without a comment.
fn words_of(line: &str) -> Option<(&str, Vec<String>)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let end = line.find(|c: char| c.is_whitespace() || c == '=')?;
    let (keyword, rest) = line.split_at(end);
    let rest = rest.trim_start();
    let rest = rest.strip_prefix('=').unwrap_or(rest);
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quoted = false;
    for c in rest.chars() {
        match c {
            '"' => quoted = !quoted,
            '#' if !quoted && word.is_empty() => break,
            c if c.is_whitespace() && !quoted => {
                if !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
            }
            c => word.push(c),
        }
    }
    if !word.is_empty() {
        words.push(word);
    }
    Some((keyword, words))
}

/// The files an `Include` names. It may have one `*` in the file name.
fn matching(word: &str, folder: &Path) -> Vec<PathBuf> {
    let path = match word.strip_prefix("~/") {
        Some(rest) => match crate::config::home_env() {
            Some(home) => PathBuf::from(home).join(rest),
            None => return Vec::new(),
        },
        None => folder.join(word),
    };
    let name = path.file_name().and_then(|name| name.to_str());
    let Some((start, end)) = name.and_then(|name| name.split_once('*')) else {
        return vec![path];
    };
    let Some(files) = path
        .parent()
        .and_then(|parent| std::fs::read_dir(parent).ok())
    else {
        return Vec::new();
    };
    let mut found = files
        .flatten()
        .filter(|file| {
            file.file_name().to_str().is_some_and(|name| {
                name.len() >= start.len() + end.len()
                    && name.starts_with(start)
                    && name.ends_with(end)
                    && (start.starts_with('.') || !name.starts_with('.'))
            })
        })
        .map(|file| file.path())
        .collect::<Vec<_>>();
    found.sort();
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str, files: &[(&str, &str)]) -> Self {
            let root =
                std::env::temp_dir().join(format!("herdr-ssh-hosts-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            for (file, text) in files {
                let path = root.join(file);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, text).unwrap();
            }
            Self(root)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn plain_host_names_are_found_and_patterns_are_not() {
        let folder = Folder::new(
            "plain",
            &[(
                "config",
                "# Host old\nHost studio laptop # mine\n  HostName studio.example\nhost = build\n\
                 HOST *.example !jump jump? -x \"desk\"\nMatch host other\n  User dev\nHost studio\n",
            )],
        );
        assert_eq!(
            hosts_in(&folder.0.join("config")),
            ["studio", "laptop", "build", "desk"]
        );
    }

    #[test]
    fn included_files_are_read_once() {
        let folder = Folder::new(
            "include",
            &[
                ("config", "Include conf.d/*.conf other\nHost studio\n"),
                ("conf.d/b.conf", "Host build\nInclude config\n"),
                ("conf.d/a.conf", "Host laptop\n"),
                ("conf.d/c.txt", "Host wrong\n"),
                ("other", "Host desk\n"),
            ],
        );
        assert_eq!(
            hosts_in(&folder.0.join("config")),
            ["studio", "laptop", "build", "desk"]
        );
    }

    #[test]
    fn no_file_has_no_hosts() {
        assert!(hosts_in(Path::new("/nonexistent/herdr/config")).is_empty());
    }
}
