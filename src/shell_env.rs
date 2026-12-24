//! The environment a terminal window would have.
//!
//! Responsibility: the PATH for spawning shells and finding AI CLIs.
//! Invariant: on Windows it comes from the registry (Machine then User),
//! because the process's own PATH may hold MSYS-style `/c/...` entries that
//! cmd cannot use when the app is launched from Git Bash or a similar shell.
//! fnm's shell variables are layered on top, as `fnm env` would in a console.

#[cfg(windows)]
use std::ffi::OsString;

/// The PATH a Windows console gets when opened from Explorer: the Machine
/// then the User environment, with `%VAR%` references expanded. The process's
/// own PATH is not merged in, since it can be unusable.
#[cfg(windows)]
pub fn windows_path() -> Option<OsString> {
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

    let read = |root, sub: &str| -> Option<String> {
        let key = RegKey::predef(root).open_subkey(sub).ok()?;
        key.get_value::<String, _>("Path").ok()
    };
    let machine = read(
        HKEY_LOCAL_MACHINE,
        "SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Environment",
    );
    let user = read(HKEY_CURRENT_USER, "Environment");
    let joined = [machine, user]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(";");
    if joined.is_empty() {
        return None;
    }
    Some(expand_windows_vars(&joined).into())
}

/// The variables `fnm env` sets for a shell, `PATH` first and prefixed by
/// fnm's multishell directory, so the fnm-managed node/npm are usable and
/// `fnm use` works inside the shell. Empty when fnm is not installed or has
/// no version to activate.
#[cfg(windows)]
pub fn fnm_env(base_path: &std::ffi::OsStr) -> Vec<(OsString, OsString)> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};

    let Some(fnm) = std::env::split_paths(base_path)
        .map(|dir| dir.join("fnm.exe"))
        .find(|candidate| candidate.is_file())
    else {
        return Vec::new();
    };
    let output = Command::new(fnm)
        .args(["env", "--json"])
        .env("PATH", base_path)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        // The app has no console of its own; without this each run would
        // flash a black window beside it.
        .creation_flags(0x0800_0000)
        .output();
    match output {
        Ok(output) if output.status.success() => fnm_vars(&output.stdout, base_path),
        _ => Vec::new(),
    }
}

/// `fnm env --json` output as shell variables, with `PATH` (the multishell
/// directory, then `base_path`) first, mirroring `fnm env --shell cmd`.
#[cfg(windows)]
fn fnm_vars(json: &[u8], base_path: &std::ffi::OsStr) -> Vec<(OsString, OsString)> {
    use std::collections::BTreeMap;

    let Ok(values) = serde_json::from_slice::<BTreeMap<String, String>>(json) else {
        return Vec::new();
    };
    let Some(multishell) = values.get("FNM_MULTISHELL_PATH") else {
        return Vec::new();
    };
    let mut path = OsString::from(multishell);
    path.push(";");
    path.push(base_path);
    let mut vars = vec![(OsString::from("PATH"), path)];
    vars.extend(
        values
            .into_iter()
            .map(|(name, value)| (name.into(), value.into())),
    );
    vars
}

/// Replaces `%NAME%` with the environment's value, as cmd does; unknown
/// names are left as they are.
#[cfg(windows)]
fn expand_windows_vars(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('%') else {
            out.push_str(&rest[start..]);
            return out;
        };
        let name = &after[..end];
        match std::env::var(name) {
            Ok(value) => out.push_str(&value),
            Err(_) => {
                out.push('%');
                out.push_str(name);
                out.push('%');
            }
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    #[cfg(windows)]
    #[test]
    fn windows_vars_expand_and_unknown_names_stay() {
        let expanded = super::expand_windows_vars("%SystemDrive%\\nowhere;100%");
        assert!(
            expanded.starts_with("C:") || expanded.starts_with("D:"),
            "{expanded}"
        );
        assert!(expanded.ends_with("\\nowhere;100%"));
    }

    #[cfg(windows)]
    #[test]
    fn fnm_json_becomes_path_first_shell_vars() {
        let vars = super::fnm_vars(
            br#"{"FNM_MULTISHELL_PATH":"C:\\ms","FNM_DIR":"C:\\fnm"}"#,
            std::ffi::OsStr::new(r"C:\Windows;C:\bin"),
        );
        assert_eq!(vars[0].0.to_string_lossy(), "PATH");
        assert_eq!(vars[0].1.to_string_lossy(), r"C:\ms;C:\Windows;C:\bin");
        assert!(
            vars.iter()
                .any(|(name, value)| name == "FNM_DIR" && value.to_string_lossy() == r"C:\fnm")
        );
        assert!(
            super::fnm_vars(b"not json", std::ffi::OsStr::new(r"C:\")).is_empty(),
            "unreadable output leaves the PATH untouched"
        );
    }
}
