//! Lists directories on an SSH host, for picking a remote project directory.
//!
//! Runs one short-lived `ssh <dest> <helper>` process (no shell on the local
//! side, no credentials stored) that lists the directory entries.

use std::process::{Command, Stdio};

use cpui::i18n::Message;

use crate::project::quote_remote_path;

#[derive(Debug, Clone)]
pub struct RemoteEntry {
    pub name: String,
}

/// Lists the entries of `remote_dir` on `dest`, sorted with directories first.
pub fn list_dir(dest: &str, remote_dir: &str) -> Result<Vec<RemoteEntry>, String> {
    let path = quote_remote_path(remote_dir);
    // POSIX sh helper: one line per directory, prefixed with ./ and ending in /.
    // Works on macOS (no GNU find -printf) and Linux alike.
    let helper = format!(
        "cd {path} && for f in .* *; do [ -d \"$f\" ] && [ \"$f\" != . ] && [ \"$f\" != .. ] && printf './%s/\\n' \"$f\"; done"
    );
    let output = Command::new("ssh")
        .arg("-o")
        .arg("BatchMode=yes")
        .arg("-o")
        .arg("ConnectTimeout=8")
        .arg(dest)
        .arg(&helper)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| {
            Message::new("error-ssh-command")
                .arg("error", e.to_string())
                .to_string()
        })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let err = if stderr.is_empty() {
            format!("ssh exited with {}", output.status)
        } else {
            stderr.lines().last().unwrap_or_default().to_string()
        };
        return Err(Message::new("ssh-browse-error")
            .arg("error", err)
            .to_string());
    }
    let mut entries: Vec<RemoteEntry> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let name = line.strip_prefix("./")?.strip_suffix('/')?;
            if name.is_empty() {
                return None;
            }
            Some(RemoteEntry {
                name: name.to_string(),
            })
        })
        .collect();
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(entries)
}

/// Normalizes a remote path the user typed or that the helper returned.
pub fn join_remote(base: &str, name: &str) -> String {
    if name == ".." {
        let trimmed = base.trim_end_matches('/');
        return match trimmed.rsplit_once('/') {
            Some((parent, _)) if !parent.is_empty() => parent.to_string(),
            _ => "/".to_string(),
        };
    }
    if name.starts_with('/') {
        return name.to_string();
    }
    if base == "/" {
        format!("/{name}")
    } else {
        format!("{}/{name}", base.trim_end_matches('/'))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_paths_join_and_ascend() {
        assert_eq!(join_remote("/home/u", "proj"), "/home/u/proj");
        assert_eq!(join_remote("/", "srv"), "/srv");
        assert_eq!(join_remote("/home/u/proj", ".."), "/home/u");
        assert_eq!(join_remote("/proj", ".."), "/");
        assert_eq!(join_remote("/home/u", "/opt/app"), "/opt/app");
        assert_eq!(join_remote("/home/u/", "proj"), "/home/u/proj");
    }
}
