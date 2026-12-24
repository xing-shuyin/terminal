//! Projects and their saved commands, persisted as JSON.

use std::path::{Path, PathBuf};

use cpui::t;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct SavedCommand {
    pub name: String,
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Project {
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub commands: Vec<SavedCommand>,
}

impl Project {
    pub fn new(name: String, path: String) -> Project {
        Project {
            name,
            path,
            commands: Vec::new(),
        }
    }

    pub fn dir(&self) -> PathBuf {
        PathBuf::from(&self.path)
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Store {
    #[serde(default)]
    pub projects: Vec<Project>,
    #[serde(default)]
    pub last_project: Option<String>,
    /// Extra arguments per AI CLI binary, such as `--model opus` for `claude`.
    #[serde(default)]
    pub ai_args: std::collections::BTreeMap<String, String>,
    /// AI CLIs the user added, beyond the built-in catalog.
    #[serde(default)]
    pub ai_custom: Vec<CustomAi>,
    /// The interface language picked in the View menu, or `None` to follow the
    /// system's preferred language.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
}

/// A user-added AI CLI, shown beside the built-in ones when its binary is found.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct CustomAi {
    pub name: String,
    pub bin: String,
}

impl Store {
    pub fn path() -> PathBuf {
        config_dir("terminal").join("projects.json")
    }

    pub fn load() -> Store {
        // Read the projects saved under the app's former name once, so that
        // renaming the app does not lose them; the next save writes the new path.
        let text = std::fs::read_to_string(Store::path())
            .or_else(|_| std::fs::read_to_string(config_dir("cpterm").join("projects.json")))
            .ok();
        text.and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        let path = Store::path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| t!("error-create-config-dir", error = e.to_string()).to_string())?;
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| t!("error-serialize-store", error = e.to_string()).to_string())?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, json).map_err(|e| {
            t!(
                "error-write-file",
                path = tmp.display().to_string(),
                error = e.to_string()
            )
            .to_string()
        })?;
        std::fs::rename(&tmp, &path).map_err(|e| {
            t!(
                "error-save-file",
                path = path.display().to_string(),
                error = e.to_string()
            )
            .to_string()
        })?;
        Ok(())
    }

    pub fn find(&self, path: &str) -> Option<usize> {
        self.projects.iter().position(|p| p.path == path)
    }

    /// The project `dir` belongs to: the exact match, or else the closest
    /// project containing it, since a terminal may run in a subdirectory.
    pub fn project_for_dir(&self, dir: &Path) -> Option<usize> {
        let dir = dir_key(dir);
        let mut best: Option<(usize, usize)> = None;
        for (index, project) in self.projects.iter().enumerate() {
            let path = dir_key(&project.dir());
            if dir == path {
                return Some(index);
            }
            if under(&path, &dir) && best.is_none_or(|(_, len)| path.len() > len) {
                best = Some((index, path.len()));
            }
        }
        best.map(|(index, _)| index)
    }
}

/// A path as a comparable string: `/` separators, no trailing separator, and
/// case folded on Windows, where the file system ignores case.
fn dir_key(path: &Path) -> String {
    let mut text = path.to_string_lossy().into_owned();
    if cfg!(windows) {
        text = text.replace('\\', "/");
    }
    while text.len() > 1 && text.ends_with('/') {
        text.pop();
    }
    if cfg!(windows) {
        text = text.to_lowercase();
    }
    text
}

/// Whether `child` is `parent` or lies below it, component-wise: `/work/a`
/// contains `/work/a/src` but not `/work/ab`.
fn under(parent: &str, child: &str) -> bool {
    if parent.ends_with('/') {
        return child.starts_with(parent);
    }
    child.starts_with(parent) && child.as_bytes().get(parent.len()) == Some(&b'/')
}

fn config_dir(app: &str) -> PathBuf {
    if cfg!(target_os = "macos") {
        return home().join("Library/Application Support").join(app);
    }
    if cfg!(windows)
        && let Some(appdata) = std::env::var_os("APPDATA")
    {
        return PathBuf::from(appdata).join(app);
    }
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
        return PathBuf::from(xdg).join(app);
    }
    home().join(".config").join(app)
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_files_load_without_ai_args() {
        let store: Store = serde_json::from_str(r#"{"projects":[],"last_project":null}"#).unwrap();
        assert!(store.ai_args.is_empty());
    }

    #[test]
    fn a_directory_belongs_to_its_project_or_closest_parent() {
        let mut store = Store::default();
        store
            .projects
            .push(Project::new("a".into(), "/work/a".into()));
        store
            .projects
            .push(Project::new("ab".into(), "/work/ab".into()));
        store
            .projects
            .push(Project::new("nested".into(), "/work/a/nested".into()));
        assert_eq!(store.project_for_dir(Path::new("/work/a")), Some(0));
        assert_eq!(store.project_for_dir(Path::new("/work/a/src")), Some(0));
        assert_eq!(store.project_for_dir(Path::new("/work/ab")), Some(1));
        assert_eq!(store.project_for_dir(Path::new("/work/abc")), None);
        assert_eq!(
            store.project_for_dir(Path::new("/work/a/nested/x")),
            Some(2),
            "the closest project wins"
        );
        assert_eq!(store.project_for_dir(Path::new("/elsewhere")), None);
    }

    #[test]
    fn ai_args_round_trip() {
        let mut store = Store::default();
        store.ai_args.insert("claude".into(), "--model opus".into());
        let json = serde_json::to_string(&store).unwrap();
        let back: Store = serde_json::from_str(&json).unwrap();
        assert_eq!(
            back.ai_args.get("claude").map(String::as_str),
            Some("--model opus")
        );
    }
}
