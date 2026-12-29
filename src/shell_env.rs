//! The environment a terminal window would have.
//!
//! Responsibility: the PATH for spawning shells and finding AI CLIs.
//! Invariant: on Windows it merges the registry PATH (Machine then User) with
//! valid Windows entries from the parent process's PATH, filtering out
//! MSYS-style `/c/...` entries that cmd cannot use when launched from Git Bash.
//! fnm's shell variables are layered on top, as `fnm env` would in a console.

#[cfg(windows)]
use std::ffi::OsString;

/// The PATH a Windows console gets: the Machine then the User environment from
/// the registry (with `%VAR%` references expanded), merged with any valid
/// Windows entries inherited from the parent process's PATH.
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
    let registry = (!joined.is_empty()).then(|| expand_windows_vars(&joined));
    let process = std::env::var_os("PATH");
    let cargo_bins = cargo_bin_dirs();
    merge_windows_paths(registry.as_deref(), process.as_deref(), &cargo_bins)
}

/// Returns existing Cargo bin directories (`$CARGO_HOME\bin` and
/// `$USERPROFILE\.cargo\bin`) so `cargo`/`rustc` are found even when the
/// user's registry `Path` omits them.
#[cfg(windows)]
fn cargo_bin_dirs() -> Vec<OsString> {
    use std::path::PathBuf;
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

    let mut dirs = Vec::new();
    let reg_var = |root, sub: &str, name: &str| -> Option<String> {
        let key = RegKey::predef(root).open_subkey(sub).ok()?;
        key.get_value::<String, _>(name).ok()
    };

    let cargo_home = std::env::var_os("CARGO_HOME")
        .or_else(|| reg_var(HKEY_CURRENT_USER, "Environment", "CARGO_HOME").map(OsString::from))
        .or_else(|| {
            reg_var(
                HKEY_LOCAL_MACHINE,
                "SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Environment",
                "CARGO_HOME",
            )
            .map(OsString::from)
        });
    if let Some(home) = cargo_home {
        let bin = PathBuf::from(home).join("bin");
        if bin.is_dir() {
            dirs.push(bin.into_os_string());
        }
    }
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        let bin = PathBuf::from(profile).join(".cargo").join("bin");
        if bin.is_dir() {
            dirs.push(bin.into_os_string());
        }
    }
    dirs
}

/// Merges registry `PATH` entries with valid Windows entries from `process` and
/// extra tool directories, skipping empty segments, MSYS `/...` paths, and
/// case-insensitive duplicates.
#[cfg(windows)]
fn merge_windows_paths(
    registry: Option<&str>,
    process: Option<&std::ffi::OsStr>,
    extra: &[OsString],
) -> Option<OsString> {
    use std::collections::HashSet;

    let mut seen: HashSet<String> = HashSet::new();
    let mut parts: Vec<OsString> = Vec::new();
    let mut push_entry = |entry: OsString| {
        let text = entry.to_string_lossy();
        let trimmed = text.trim();
        if trimmed.is_empty() || trimmed.starts_with('/') {
            return;
        }
        let key = trimmed.trim_end_matches('\\').to_ascii_lowercase();
        if seen.insert(key) {
            parts.push(OsString::from(trimmed));
        }
    };

    if let Some(reg) = registry {
        for entry in std::env::split_paths(reg) {
            push_entry(entry.into_os_string());
        }
    }
    if let Some(proc_path) = process {
        for entry in std::env::split_paths(proc_path) {
            push_entry(entry.into_os_string());
        }
    }
    for entry in extra {
        push_entry(entry.clone());
    }

    if parts.is_empty() {
        return None;
    }
    std::env::join_paths(parts).ok()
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

/// Formats file paths for pasting into a shell, quoting paths with spaces or
/// shell metacharacters and joining multiple paths with spaces.
pub fn format_paste_paths(paths: &[std::path::PathBuf]) -> Option<String> {
    if paths.is_empty() {
        return None;
    }
    let formatted: Vec<String> = paths
        .iter()
        .map(|p| {
            let s = p.to_string_lossy();
            if s.contains([' ', '\t', '&', '(', ')', '^', ';', '\'']) {
                format!("\"{s}\"")
            } else {
                s.into_owned()
            }
        })
        .collect();
    Some(formatted.join(" "))
}

/// Opens a web link with the platform's default browser. Only http(s) is
/// accepted, so terminal output cannot launch local programs or `file:` paths.
pub fn open_url(url: &str) -> bool {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return false;
    }
    #[cfg(windows)]
    {
        let wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() };

        #[link(name = "shell32")]
        unsafe extern "system" {
            fn ShellExecuteW(
                hwnd: *mut core::ffi::c_void,
                operation: *const u16,
                file: *const u16,
                parameters: *const u16,
                directory: *const u16,
                show_cmd: i32,
            ) -> *mut core::ffi::c_void;
        }

        let operation = wide("open");
        let target = wide(url);
        // ShellExecuteW returns a value > 32 on success; going through it
        // avoids handing the URL to a shell, where `&` would split it.
        let result = unsafe {
            ShellExecuteW(
                core::ptr::null_mut(),
                operation.as_ptr(),
                target.as_ptr(),
                core::ptr::null(),
                core::ptr::null(),
                1,
            )
        };
        result as usize > 32
    }
    #[cfg(not(windows))]
    {
        let program = if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        std::process::Command::new(program)
            .arg(url)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .is_ok()
    }
}

/// Reads file paths from the system clipboard (`CF_HDROP` on Windows).
#[cfg(windows)]
pub fn clipboard_files() -> Option<Vec<std::path::PathBuf>> {
    use std::os::windows::ffi::OsStringExt;
    use std::path::PathBuf;

    const CF_HDROP: u32 = 15;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn OpenClipboard(h_wnd_new_owner: *mut core::ffi::c_void) -> i32;
        fn CloseClipboard() -> i32;
        fn GetClipboardData(u_format: u32) -> *mut core::ffi::c_void;
    }

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn DragQueryFileW(
            h_drop: *mut core::ffi::c_void,
            i_file: u32,
            lpsz_file: *mut u16,
            cch: u32,
        ) -> u32;
    }

    unsafe {
        if OpenClipboard(core::ptr::null_mut()) == 0 {
            return None;
        }
        struct ClipboardGuard;
        impl Drop for ClipboardGuard {
            fn drop(&mut self) {
                unsafe {
                    CloseClipboard();
                }
            }
        }
        let _guard = ClipboardGuard;

        let hdrop = GetClipboardData(CF_HDROP);
        if hdrop.is_null() {
            return None;
        }
        let count = DragQueryFileW(hdrop, u32::MAX, core::ptr::null_mut(), 0);
        if count == 0 {
            return None;
        }
        let mut paths = Vec::with_capacity(count as usize);
        for i in 0..count {
            let len = DragQueryFileW(hdrop, i, core::ptr::null_mut(), 0);
            if len == 0 {
                continue;
            }
            let mut buf = vec![0u16; len as usize + 1];
            let copied = DragQueryFileW(hdrop, i, buf.as_mut_ptr(), len + 1);
            if copied > 0 {
                let os = OsString::from_wide(&buf[..copied as usize]);
                paths.push(PathBuf::from(os));
            }
        }
        (!paths.is_empty()).then_some(paths)
    }
}

#[cfg(not(windows))]
pub fn clipboard_files() -> Option<Vec<std::path::PathBuf>> {
    None
}

/// Returns clipboard text, or formatted file paths when files were copied.
pub fn clipboard_paste_text(ui: &cpui::Ui<'_>) -> Option<String> {
    if let Some(text) = ui.clipboard_text()
        && !text.is_empty()
    {
        return Some(text);
    }
    clipboard_files().and_then(|paths| format_paste_paths(&paths))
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

    #[cfg(windows)]
    #[test]
    fn merge_keeps_process_paths_and_drops_msys_and_dups() {
        let merged = super::merge_windows_paths(
            Some(r"C:\Windows\System32;C:\Tools\"),
            Some(std::ffi::OsStr::new(
                r"/usr/bin;/c/Windows;c:\tools;C:\Users\dev\.cargo\bin",
            )),
            &[
                std::ffi::OsString::from(r"C:\Users\dev\.cargo\bin"),
                std::ffi::OsString::from(r"D:\custom\bin"),
            ],
        )
        .expect("merged path");
        assert_eq!(
            merged.to_string_lossy(),
            r"C:\Windows\System32;C:\Tools\;C:\Users\dev\.cargo\bin;D:\custom\bin"
        );
    }

    #[test]
    fn format_paste_paths_quotes_spaces() {
        let paths = vec![
            std::path::PathBuf::from(r"D:\terminal\README.md"),
            std::path::PathBuf::from(r"C:\My Docs\a file.txt"),
        ];
        assert_eq!(
            super::format_paste_paths(&paths).as_deref(),
            Some(r#"D:\terminal\README.md "C:\My Docs\a file.txt""#)
        );
        assert_eq!(super::format_paste_paths(&[]), None);
    }
}
