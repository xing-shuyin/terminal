//! The environment a terminal window would have.
//!
//! Responsibility: the PATH for spawning shells and finding AI CLIs.
//! Invariant: on Windows it comes from the registry (Machine then User),
//! because the process's own PATH may hold MSYS-style `/c/...` entries that
//! cmd cannot use when the app is launched from Git Bash or a similar shell.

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
        assert!(expanded.starts_with("C:") || expanded.starts_with("D:"), "{expanded}");
        assert!(expanded.ends_with("\\nowhere;100%"));
    }
}
