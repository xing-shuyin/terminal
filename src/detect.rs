//! Detects the commands a project offers, from the files it keeps:
//! package.json scripts, Makefile targets, justfile recipes, pyproject
//! scripts, Cargo, Go and Docker Compose. Mirrors the detection the
//! pi-web-ui terminal does on the server, in Rust.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

const MAX_BYTES: u64 = 512 * 1024;
const MAX_COMMANDS: usize = 60;

#[derive(Clone, Debug, PartialEq)]
pub struct DetectedCommand {
    pub name: String,
    pub command: String,
    pub description: Option<String>,
    pub source: &'static str,
}

pub fn detect(dir: &Path) -> Vec<DetectedCommand> {
    let mut found = Collector::default();
    package_scripts(dir, &mut found);
    makefile_targets(dir, &mut found);
    justfile_recipes(dir, &mut found);
    pyproject_scripts(dir, &mut found);
    cargo_commands(dir, &mut found);
    go_commands(dir, &mut found);
    compose_commands(dir, &mut found);
    found.commands
}

// ------------------------------------------------------------------ AI CLIs

/// A known AI command-line tool: what to call it, and whether it is here.
#[derive(Clone, Debug, PartialEq)]
pub struct AiCli {
    pub name: String,
    pub bin: String,
    pub vendor: String,
    pub installed: bool,
    pub version: Option<String>,
    /// The executable found on PATH, so runs work even when the shell's own
    /// PATH lacks its directory (as with fnm/nvm installs).
    pub exe: Option<PathBuf>,
    /// Added by the user, so it can be removed again.
    pub custom: bool,
}

/// The AI CLIs looked for, in display order.
const AI_CLIS: [(&str, &str, &str); 19] = [
    ("Claude Code", "claude", "Anthropic"),
    ("Codex", "codex", "OpenAI"),
    ("Gemini CLI", "gemini", "Google"),
    ("OpenCode", "opencode", "OpenCode"),
    ("Cursor Agent", "cursor-agent", "Cursor"),
    ("Aider", "aider", "Aider"),
    ("Agy", "agy", "Agy"),
    ("Qwen Code", "qwen", "Alibaba"),
    ("Amp", "amp", "Sourcegraph"),
    ("Copilot CLI", "copilot", "GitHub"),
    ("Crush", "crush", "Charm"),
    ("Goose", "goose", "Block"),
    ("Droid", "droid", "Factory"),
    ("OpenHands", "openhands", "All Hands"),
    ("Ollama", "ollama", "本地模型"),
    ("llm", "llm", "Datasette"),
    ("ShellGPT", "sgpt", "ShellGPT"),
    ("aichat", "aichat", "aichat"),
    ("mods", "mods", "Charm"),
];

/// Every known AI CLI, none checked yet: the built-in catalog plus the user's
/// own, as `(name, bin)`.
pub fn ai_cli_catalog(custom: &[(String, String)]) -> Vec<AiCli> {
    AI_CLIS
        .iter()
        .map(|&(name, bin, vendor)| AiCli {
            name: name.to_string(),
            bin: bin.to_string(),
            vendor: vendor.to_string(),
            installed: false,
            version: None,
            exe: None,
            custom: false,
        })
        .chain(custom.iter().map(|(name, bin)| AiCli {
            name: name.clone(),
            bin: bin.clone(),
            vendor: "自定义".to_string(),
            installed: false,
            version: None,
            exe: None,
            custom: true,
        }))
        .collect()
}

/// Checks each known AI CLI against the login shell's PATH and asks it for
/// its version. Blocking: run it on a background thread.
pub fn scan_ai_clis(custom: &[(String, String)]) -> Vec<AiCli> {
    let path = login_path();
    ai_cli_catalog(custom)
        .into_iter()
        .map(|mut cli| {
            if let Some(exe) = find_exe(&path, &cli.bin) {
                cli.installed = true;
                cli.version = probe_version(&exe, &path);
                cli.exe = Some(exe);
            }
            cli
        })
        .collect()
}

/// Whether `bin` is found on the PATH a terminal would have, as a quick check
/// before a CLI is added by hand.
pub fn find_ai_cli(bin: &str) -> bool {
    find_exe(&login_path(), bin).is_some()
}

/// The PATH a terminal would have: the login shell's on Unix, so that tools
/// installed by fnm, nvm or Homebrew are found even when the app was opened
/// from Finder; on Windows the registry's plus fnm's, which cmd can use.
fn login_path() -> std::ffi::OsString {
    #[cfg(windows)]
    if let Some(path) = crate::shell_env::windows_path() {
        return crate::shell_env::fnm_env(&path)
            .into_iter()
            .find(|(name, _)| name == "PATH")
            .map(|(_, value)| value)
            .unwrap_or(path);
    }
    #[cfg(unix)]
    if let Some(path) = interactive_login_path() {
        return path;
    }
    std::env::var_os("PATH").unwrap_or_default()
}

const PATH_START: &str = "__TERMINAL_PATH__";
const PATH_END: &str = "__TERMINAL_END__";

/// The user's shell PATH, probed interactively and as a login shell: version
/// managers (fnm, nvm) are set up in `.zshrc`, which only an interactive
/// shell reads, while Homebrew and friends live in profile files.
///
/// Compiled on every platform so the Unix branch is type-checked everywhere;
/// only called on Unix.
#[cfg_attr(windows, allow(dead_code))]
fn interactive_login_path() -> Option<std::ffi::OsString> {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| {
        if cfg!(target_os = "macos") {
            "/bin/zsh".into()
        } else {
            "/bin/sh".into()
        }
    });
    // Markers keep banners and prompts printed by rc files out of the value.
    let probe = format!("printf '{PATH_START}%s{PATH_END}' \"$PATH\"");
    // Interactive first; a shell whose rc files break the probe still gets
    // the plain login answer.
    ["-ilc", "-lc"].into_iter().find_map(|flags| {
        let mut command = std::process::Command::new(&shell);
        command.args([flags, probe.as_str()]);
        run_with_timeout(command, std::time::Duration::from_secs(5))
            .and_then(|out| marked_path(&out.stdout))
    })
}

fn marked_path(stdout: &[u8]) -> Option<std::ffi::OsString> {
    let text = String::from_utf8_lossy(stdout);
    let start = text.find(PATH_START)? + PATH_START.len();
    let end = text[start..].find(PATH_END)? + start;
    let path = text[start..end].trim();
    (!path.is_empty()).then(|| path.into())
}

/// Runs `command` to completion, killing it after `timeout`: rc files that
/// hang must not keep the scan waiting forever.
fn run_with_timeout(
    mut command: std::process::Command,
    timeout: std::time::Duration,
) -> Option<std::process::Output> {
    use std::process::Stdio;
    use std::time::Instant;

    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    child.wait_with_output().ok()
}

fn find_exe(path: &std::ffi::OsStr, bin: &str) -> Option<PathBuf> {
    for dir in std::env::split_paths(path) {
        // On Windows the extensionless file is usually a shell script, so the
        // cmd/exe variant cmd can actually run comes first.
        #[cfg(windows)]
        for ext in ["exe", "cmd", "bat"] {
            let candidate = dir.join(format!("{bin}.{ext}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        let candidate = dir.join(bin);
        if is_executable(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn is_executable(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

/// Runs `exe --version`, giving up after a few seconds, and keeps the first
/// non-empty line of what it printed.
fn probe_version(exe: &Path, path: &std::ffi::OsStr) -> Option<String> {
    use std::process::Command;

    let mut command = if cfg!(windows) {
        // npm installs CLIs as .cmd shims, which CreateProcess cannot run
        // directly: go through cmd, which resolves them on PATH.
        let name = exe
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| exe.to_string_lossy().into_owned());
        let mut command = Command::new("cmd");
        command.arg("/C").arg(format!("{name} --version"));
        // Without CREATE_NO_WINDOW this helper console flashes a black window
        // beside the GUI app, which has no console of its own.
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }
        command
    } else {
        let mut command = Command::new(exe);
        command.arg("--version");
        command
    };
    command.env("PATH", path);
    let out = run_with_timeout(command, std::time::Duration::from_millis(2500))?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    clean_version(&stdout).or_else(|| clean_version(&stderr))
}

fn clean_version(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| line.chars().take(48).collect())
}

#[derive(Default)]
struct Collector {
    commands: Vec<DetectedCommand>,
    seen: HashSet<String>,
}

impl Collector {
    fn push(
        &mut self,
        name: impl Into<String>,
        command: String,
        description: Option<String>,
        source: &'static str,
    ) {
        if self.commands.len() >= MAX_COMMANDS || !self.seen.insert(command.clone()) {
            return;
        }
        self.commands.push(DetectedCommand {
            name: name.into(),
            command,
            description,
            source,
        });
    }
}

fn read_text(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

fn exists(dir: &Path, name: &str) -> bool {
    dir.join(name).exists()
}

// ---------------------------------------------------------------- package.json

fn package_scripts(dir: &Path, found: &mut Collector) {
    let Some(text) = read_text(&dir.join("package.json")) else {
        return;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return;
    };
    let declared = value.get("packageManager").and_then(|v| v.as_str());
    let pm = detect_package_manager(dir, declared);
    let runner = |script: &str| match pm {
        "yarn" => format!("yarn {script}"),
        "pnpm" => format!("pnpm run {script}"),
        "bun" => format!("bun run {script}"),
        _ => format!("npm run {script}"),
    };
    let Some(scripts) = value.get("scripts").and_then(|v| v.as_object()) else {
        return;
    };
    let mut entries: Vec<(&String, &serde_json::Value)> = scripts.iter().collect();
    entries.sort_by_key(|(name, _)| (script_priority(name), name.to_string()));
    for (name, body) in entries {
        let Some(body) = body.as_str() else {
            continue;
        };
        found.push(
            name.clone(),
            runner(name),
            Some(body.to_string()),
            "package.json",
        );
    }
}

fn detect_package_manager(dir: &Path, declared: Option<&str>) -> &'static str {
    if exists(dir, "bun.lock") || exists(dir, "bun.lockb") {
        return "bun";
    }
    if exists(dir, "pnpm-lock.yaml") {
        return "pnpm";
    }
    if exists(dir, "yarn.lock") {
        return "yarn";
    }
    if exists(dir, "package-lock.json") {
        return "npm";
    }
    match declared.and_then(|d| d.split('@').next()).map(str::trim) {
        Some("bun") => "bun",
        Some("pnpm") => "pnpm",
        Some("yarn") => "yarn",
        _ => "npm",
    }
}

fn script_priority(name: &str) -> usize {
    const ORDER: [&str; 12] = [
        "dev",
        "start",
        "serve",
        "build",
        "test",
        "lint",
        "typecheck",
        "check",
        "format",
        "clean",
        "preview",
        "watch",
    ];
    ORDER.iter().position(|n| *n == name).unwrap_or(ORDER.len())
}

// ------------------------------------------------------------------- Makefile

fn makefile_targets(dir: &Path, found: &mut Collector) {
    let Some(name) = ["Makefile", "makefile", "GNUmakefile"]
        .into_iter()
        .find(|n| exists(dir, n))
    else {
        return;
    };
    let Some(text) = read_text(&dir.join(name)) else {
        return;
    };
    for target in rule_targets(&text, false) {
        found.push(
            target.clone(),
            format!("make {target}"),
            Some(name.to_string()),
            "Makefile",
        );
    }
}

/// Targets of a Makefile-like file, in order, deduplicated.
fn rule_targets(text: &str, just: bool) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for line in text.lines() {
        if line.starts_with('\t') || line.starts_with('#') {
            continue;
        }
        let trimmed = line.trim_end();
        if trimmed.is_empty() {
            continue;
        }
        if just
            && (trimmed.starts_with("set ")
                || trimmed.starts_with("export ")
                || trimmed.starts_with("alias ")
                || trimmed.starts_with("mod "))
        {
            continue;
        }
        let Some(colon) = trimmed.find(':') else {
            continue;
        };
        let rest = &trimmed[colon + 1..];
        if rest.starts_with('=') || rest.starts_with(":=") {
            continue;
        }
        let head = trimmed[..colon].trim();
        let target = if just {
            head.split_whitespace().next().unwrap_or("")
        } else {
            head
        };
        if target.is_empty() || target.contains(char::is_whitespace) {
            continue;
        }
        if target.starts_with('.') || target.starts_with('%') || target.contains('$') {
            continue;
        }
        let valid = target
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '/'));
        let artifact = [".o", ".c", ".a", ".h", ".dylib", ".so"]
            .iter()
            .any(|ext| target.ends_with(ext));
        if valid && !artifact && seen.insert(target.to_string()) {
            out.push(target.to_string());
            if out.len() >= 30 {
                break;
            }
        }
    }
    out
}

// -------------------------------------------------------------------- justfile

fn justfile_recipes(dir: &Path, found: &mut Collector) {
    let Some(name) = ["justfile", "Justfile", ".justfile"]
        .into_iter()
        .find(|n| exists(dir, n))
    else {
        return;
    };
    let Some(text) = read_text(&dir.join(name)) else {
        return;
    };
    for recipe in rule_targets(&text, true) {
        found.push(
            recipe.clone(),
            format!("just {recipe}"),
            Some(name.to_string()),
            "justfile",
        );
    }
}

// ---------------------------------------------------------------- pyproject.toml

fn pyproject_scripts(dir: &Path, found: &mut Collector) {
    let Some(text) = read_text(&dir.join("pyproject.toml")) else {
        return;
    };
    let uv = exists(dir, "uv.lock");
    let mut section = String::new();
    let mut seen = HashSet::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line.trim_matches(['[', ']']).trim().to_string();
            continue;
        }
        let Some(eq) = line.find('=') else {
            continue;
        };
        let key = line[..eq]
            .trim()
            .trim_matches('"')
            .trim_matches('\'')
            .to_string();
        if key.is_empty() || !seen.insert(key.clone()) {
            continue;
        }
        let command = match section.as_str() {
            "project.scripts" | "tool.poetry.scripts" => {
                if uv {
                    Some(format!("uv run {key}"))
                } else {
                    Some(key.clone())
                }
            }
            "tool.pdm.scripts" => Some(format!("pdm run {key}")),
            "tool.poe.tasks" => Some(format!("poe {key}")),
            "tool.uv.scripts" => Some(format!("uv run {key}")),
            _ => None,
        };
        if let Some(command) = command {
            found.push(key, command, Some(section.clone()), "pyproject.toml");
        }
    }
    if text.contains("[tool.pytest") || dir.join("tests").is_dir() {
        found.push(
            "pytest",
            if uv {
                "uv run pytest".into()
            } else {
                "pytest".into()
            },
            Some("pytest".into()),
            "pyproject.toml",
        );
    }
}

// ------------------------------------------------------------------- Cargo.toml

fn cargo_commands(dir: &Path, found: &mut Collector) {
    let Some(text) = read_text(&dir.join("Cargo.toml")) else {
        return;
    };
    let workspace = text.contains("[workspace]") && !text.contains("[package]");
    if dir.join("src/main.rs").exists() || text.contains("[[bin]]") {
        found.push("cargo run", "cargo run".into(), None, "Cargo.toml");
    }
    found.push("cargo build", "cargo build".into(), None, "Cargo.toml");
    found.push("cargo test", "cargo test".into(), None, "Cargo.toml");
    found.push("cargo check", "cargo check".into(), None, "Cargo.toml");
    if !workspace {
        found.push(
            "cargo clippy",
            "cargo clippy --all-targets".into(),
            None,
            "Cargo.toml",
        );
        found.push("cargo fmt", "cargo fmt".into(), None, "Cargo.toml");
    }
}

// ---------------------------------------------------------------------- go.mod

fn go_commands(dir: &Path, found: &mut Collector) {
    let Some(text) = read_text(&dir.join("go.mod")) else {
        return;
    };
    if !text.trim_start().starts_with("module ") {
        return;
    }
    found.push("go run", "go run .".into(), None, "go.mod");
    found.push("go build", "go build ./...".into(), None, "go.mod");
    found.push("go test", "go test ./...".into(), None, "go.mod");
}

// -------------------------------------------------------------- Docker Compose

fn compose_commands(dir: &Path, found: &mut Collector) {
    let name = [
        "compose.yaml",
        "compose.yml",
        "docker-compose.yml",
        "docker-compose.yaml",
    ]
    .into_iter()
    .find(|n| exists(dir, n));
    let Some(name) = name else {
        return;
    };
    found.push(
        "compose up",
        "docker compose up".into(),
        Some(name.into()),
        name_source(),
    );
    found.push(
        "compose up -d",
        "docker compose up -d".into(),
        Some(name.into()),
        name_source(),
    );
    found.push(
        "compose down",
        "docker compose down".into(),
        Some(name.into()),
        name_source(),
    );
    found.push(
        "compose logs",
        "docker compose logs -f".into(),
        Some(name.into()),
        name_source(),
    );
}

fn name_source() -> &'static str {
    "compose"
}

/// The nearest directory at or above `start` that looks like a project root.
pub fn project_root(start: &Path) -> PathBuf {
    const MARKERS: [&str; 14] = [
        "package.json",
        "Cargo.toml",
        "go.mod",
        "pyproject.toml",
        "Makefile",
        "makefile",
        "justfile",
        "Justfile",
        "docker-compose.yml",
        "compose.yaml",
        ".git",
        "uv.lock",
        "bun.lock",
        "pnpm-lock.yaml",
    ];
    let mut dir = Some(start);
    while let Some(current) = dir {
        if MARKERS.iter().any(|m| current.join(m).exists()) {
            return current.to_path_buf();
        }
        dir = current.parent();
    }
    start.to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("terminal-detect-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn package_scripts_follow_the_lockfile() {
        let dir = scratch("npm");
        std::fs::write(
            dir.join("package.json"),
            r#"{"scripts":{"build":"tsc","dev":"vite","test":"vitest"}}"#,
        )
        .unwrap();
        let commands = detect(&dir);
        assert_eq!(commands[0].command, "npm run dev", "dev comes first");
        assert!(commands.iter().any(|c| c.command == "npm run build"));

        std::fs::write(dir.join("pnpm-lock.yaml"), "").unwrap();
        let commands = detect(&dir);
        assert_eq!(commands[0].command, "pnpm run dev");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn makefile_and_cargo_are_detected() {
        let dir = scratch("make");
        std::fs::write(
            dir.join("Makefile"),
            "all: build\n\nbuild:\n\tcargo build\n\ntest: build\n\tcargo test\n",
        )
        .unwrap();
        std::fs::write(dir.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/main.rs"), "fn main() {}").unwrap();
        let commands = detect(&dir);
        let all: Vec<&str> = commands.iter().map(|c| c.command.as_str()).collect();
        assert!(all.contains(&"make build"));
        assert!(all.contains(&"make test"));
        assert!(all.contains(&"cargo run"));
        assert!(all.contains(&"cargo test"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn project_root_walks_up() {
        let dir = scratch("root");
        let nested = dir.join("a/b/c");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(dir.join("package.json"), "{}").unwrap();
        assert_eq!(project_root(&nested), dir);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_ai_cli_catalog_is_unique() {
        let catalog = ai_cli_catalog(&[("Mine".into(), "mine".into())]);
        assert!(catalog.iter().any(|c| c.bin == "claude"));
        assert!(catalog.iter().any(|c| c.bin == "opencode"));
        assert!(catalog.iter().any(|c| c.bin == "mine" && c.custom));
        let bins: HashSet<&str> = catalog.iter().map(|c| c.bin.as_str()).collect();
        assert_eq!(bins.len(), catalog.len(), "no binary is listed twice");
    }

    #[test]
    fn versions_keep_the_first_line_only() {
        assert_eq!(
            clean_version("\n  2.1.0 (Claude Code) \nextra"),
            Some("2.1.0 (Claude Code)".into())
        );
        assert_eq!(clean_version("   \n\t"), None);
        let long = clean_version(&"x".repeat(100)).unwrap();
        assert_eq!(long.chars().count(), 48);
    }

    #[test]
    fn the_path_is_read_between_markers() {
        let noisy =
            b"Welcome!\n__TERMINAL_PATH__/usr/bin:/opt/homebrew/bin__TERMINAL_END__\nprompt$ ";
        assert_eq!(
            marked_path(noisy).map(|p| p.to_string_lossy().into_owned()),
            Some("/usr/bin:/opt/homebrew/bin".to_string())
        );
        assert_eq!(
            marked_path(b"__TERMINAL_PATH__x__TERMINAL_END__"),
            Some("x".into())
        );
        assert_eq!(marked_path(b"no markers here"), None);
        assert_eq!(
            marked_path(b"__TERMINAL_PATH____TERMINAL_END__"),
            None,
            "an empty PATH is no answer"
        );
    }

    #[test]
    fn a_quick_helper_returns_its_output() {
        let command = if cfg!(windows) {
            let mut command = std::process::Command::new("cmd");
            command.args(["/C", "echo hi"]);
            command
        } else {
            let mut command = std::process::Command::new("printf");
            command.arg("hi");
            command
        };
        let out = run_with_timeout(command, std::time::Duration::from_secs(5)).expect("output");
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "hi");
    }

    #[test]
    fn executables_are_found_on_the_path() {
        let dir = scratch("exe");
        let exe = dir.join("my-cli");
        std::fs::write(&exe, "#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let path = dir.clone().into_os_string();
        assert_eq!(find_exe(&path, "my-cli"), Some(exe));
        assert_eq!(find_exe(&path, "not-there"), None);
        let _ = std::fs::remove_dir_all(dir);
    }
}
