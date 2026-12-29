//! Turns CPUI key presses into the bytes a PTY expects: control characters,
//! escape sequences for the arrows and function keys, and meta (Option) input.

use cpui::{Key, KeyCode, Mods, Shortcut};

#[derive(Default, Debug)]
pub struct Encoded {
    pub bytes: Vec<u8>,
    /// The user asked to copy the selection (Command + C).
    pub copy: bool,
    /// The user asked to paste from the clipboard (Ctrl+V or Ctrl+Shift+V
    /// outside Apple platforms, Shift+Insert too). The matching text that CPUI
    /// put in the frame is dropped, so the paste lands once.
    pub paste: bool,
}

fn is_apple() -> bool {
    cfg!(any(target_os = "macos", target_os = "ios"))
}

/// Whether CPUI itself reads the clipboard for this shortcut and hands the text
/// over in the frame's `text` (see `Input::push_shortcut`).
fn cpui_pastes(shortcut: &Shortcut) -> bool {
    match shortcut.key {
        KeyCode::Char('v') => {
            if is_apple() {
                shortcut.mods.cmd
            } else {
                shortcut.mods.ctrl
            }
        }
        KeyCode::Named(Key::Insert) => !is_apple() && shortcut.mods.shift && !shortcut.mods.ctrl,
        _ => false,
    }
}

fn modifier(m: Mods) -> u8 {
    1 + u8::from(m.shift) + 2 * u8::from(m.alt) + 4 * u8::from(m.ctrl)
}

fn csi(bytes: &mut Vec<u8>, params: &str, last: char) {
    bytes.extend_from_slice(b"\x1b[");
    bytes.extend_from_slice(params.as_bytes());
    let mut buf = [0u8; 4];
    bytes.extend_from_slice(last.encode_utf8(&mut buf).as_bytes());
}

/// Encodes the frame's key presses and text.
///
/// Plain characters travel through `text`; shortcuts are handled here so that
/// Control and Option keep their terminal meaning, which a text input would
/// otherwise consume.
pub fn encode(shortcuts: &[Shortcut], text: &str, has_selection: bool) -> Encoded {
    let mut out = Encoded::default();

    // A paste shortcut makes CPUI push the clipboard into `text`. Outside Apple
    // platforms we read the clipboard ourselves (so copied files become quoted
    // paths) and drop that text, or every paste would land twice.
    let pastes = !is_apple() && shortcuts.iter().any(cpui_pastes);
    out.paste = pastes;

    // Option + character is meta input: send ESC and the character, and drop
    // the composed character the platform would have produced as text.
    let meta_char = shortcuts
        .iter()
        .any(|s| s.mods.alt && matches!(s.key, KeyCode::Char(_)));
    let ctrl_space = shortcuts
        .iter()
        .any(|s| s.mods.ctrl && matches!(s.key, KeyCode::Char(' ')));
    if !meta_char && !ctrl_space && !pastes {
        out.bytes.extend_from_slice(text.as_bytes());
    }

    for shortcut in shortcuts {
        // Handled above by reading the clipboard.
        if pastes && cpui_pastes(shortcut) {
            continue;
        }
        let Mods {
            cmd,
            ctrl,
            alt,
            shift,
        } = shortcut.mods;
        match shortcut.key {
            KeyCode::Char(c) => {
                if cmd {
                    // Command belongs to the app. Command + C copies a
                    // selection; other Command keys are app actions or paste,
                    // whose text arrives as text.
                    if c == 'c' && has_selection {
                        out.copy = true;
                    }
                } else if ctrl {
                    // Windows consoles copy an active selection with plain
                    // Ctrl+C and paste with Ctrl+V; elsewhere, Ctrl+Shift+C /
                    // Ctrl+Shift+V copy and paste so Ctrl+C / Ctrl+V keep
                    // their terminal meanings.
                    if !is_apple() && c == 'c' && (shift || (cfg!(windows) && has_selection)) {
                        out.copy = has_selection;
                    } else if let Some(byte) = control_byte(c) {
                        out.bytes.push(byte);
                    }
                } else if alt {
                    out.bytes.push(0x1b);
                    let mut buf = [0u8; 4];
                    out.bytes
                        .extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
                }
                // Plain and shifted characters come with the text.
            }
            KeyCode::Named(key) => {
                if cmd {
                    continue;
                }
                if let Some(bytes) = named(key, shortcut.mods) {
                    out.bytes.extend_from_slice(&bytes);
                }
            }
        }
    }
    out
}

fn control_byte(c: char) -> Option<u8> {
    match c {
        '@' | '`' | ' ' => Some(0x00),
        'a'..='z' => Some(c as u8 - b'a' + 1),
        'A'..='Z' => Some(c as u8 - b'A' + 1),
        '[' => Some(0x1b),
        '\\' => Some(0x1c),
        ']' => Some(0x1d),
        '^' => Some(0x1e),
        '_' => Some(0x1f),
        '?' => Some(0x7f),
        _ => None,
    }
}

fn named(key: Key, m: Mods) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    let param = modifier(m);
    let modified = param > 1;
    match key {
        Key::Enter => {
            if m.alt {
                bytes.extend_from_slice(b"\x1b\r");
            } else {
                bytes.push(b'\r');
            }
        }
        Key::Tab => {
            if m.shift {
                bytes.extend_from_slice(b"\x1b[Z");
            } else {
                bytes.push(b'\t');
            }
        }
        Key::Backspace => {
            if m.ctrl {
                bytes.push(0x17);
            } else if m.alt {
                bytes.extend_from_slice(b"\x1b\x7f");
            } else {
                bytes.push(0x7f);
            }
        }
        Key::Escape => bytes.push(0x1b),
        Key::Space => {
            if m.ctrl {
                bytes.push(0x00);
            } else if m.alt {
                bytes.extend_from_slice(b"\x1b ");
            } else {
                // Plain space comes with the text.
                return None;
            }
        }
        Key::Left | Key::Right if (m.ctrl || m.alt) && !m.shift => {
            // Readline's word movement, understood by most shells.
            bytes.extend_from_slice(if key == Key::Left { b"\x1bb" } else { b"\x1bf" });
        }
        Key::Left | Key::Right | Key::Up | Key::Down => {
            let last = match key {
                Key::Up => 'A',
                Key::Down => 'B',
                Key::Right => 'C',
                _ => 'D',
            };
            csi_mod(&mut bytes, param, last);
        }
        Key::Home | Key::End => {
            let last = if key == Key::Home { 'H' } else { 'F' };
            csi_mod(&mut bytes, param, last);
        }
        Key::PageUp => csi_tilde(&mut bytes, 5, param),
        Key::PageDown => csi_tilde(&mut bytes, 6, param),
        Key::Insert => csi_tilde(&mut bytes, 2, param),
        Key::Delete => csi_tilde(&mut bytes, 3, param),
        Key::F1
        | Key::F2
        | Key::F3
        | Key::F4
        | Key::F5
        | Key::F6
        | Key::F7
        | Key::F8
        | Key::F9
        | Key::F10
        | Key::F11
        | Key::F12 => {
            let n = match key {
                Key::F1 => 1,
                Key::F2 => 2,
                Key::F3 => 3,
                Key::F4 => 4,
                Key::F5 => 5,
                Key::F6 => 6,
                Key::F7 => 7,
                Key::F8 => 8,
                Key::F9 => 9,
                Key::F10 => 10,
                Key::F11 => 11,
                _ => 12,
            };
            if n <= 4 {
                if modified {
                    csi(&mut bytes, &format!("1;{param}"), char::from(b'P' + n - 1));
                } else {
                    bytes.extend_from_slice(b"\x1bO");
                    bytes.push(b'P' + n - 1);
                }
            } else {
                let code = match n {
                    5 => 15,
                    6 => 17,
                    7 => 18,
                    8 => 19,
                    9 => 20,
                    10 => 21,
                    11 => 23,
                    _ => 24,
                };
                csi_tilde(&mut bytes, code, param);
            }
        }
        _ => return None,
    }
    Some(bytes)
}

fn csi_mod(bytes: &mut Vec<u8>, param: u8, last: char) {
    if param <= 1 {
        csi(bytes, "", last);
    } else {
        csi(bytes, &format!("1;{param}"), last);
    }
}

fn csi_tilde(bytes: &mut Vec<u8>, code: u8, param: u8) {
    if param <= 1 {
        csi(bytes, &code.to_string(), '~');
    } else {
        csi(bytes, &format!("{code};{param}"), '~');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shortcut(mods: Mods, key: KeyCode) -> Shortcut {
        Shortcut { mods, key }
    }

    #[test]
    fn typed_text_goes_through() {
        let out = encode(
            &[shortcut(Mods::default(), KeyCode::Char('l'))],
            "ls",
            false,
        );
        assert_eq!(out.bytes, b"ls");
    }

    #[test]
    fn control_and_meta() {
        let ctrl_c = shortcut(
            Mods {
                ctrl: true,
                ..Mods::default()
            },
            KeyCode::Char('c'),
        );
        assert_eq!(encode(&[ctrl_c], "", false).bytes, vec![3]);
        let alt_b = shortcut(
            Mods {
                alt: true,
                ..Mods::default()
            },
            KeyCode::Char('b'),
        );
        assert_eq!(
            encode(&[alt_b], "∫", false).bytes,
            b"\x1bb",
            "the composed text is dropped"
        );
    }

    #[test]
    fn named_keys() {
        let plain = |key| shortcut(Mods::default(), KeyCode::Named(key));
        assert_eq!(encode(&[plain(Key::Up)], "", false).bytes, b"\x1b[A");
        assert_eq!(encode(&[plain(Key::Enter)], "", false).bytes, b"\r");
        assert_eq!(encode(&[plain(Key::PageDown)], "", false).bytes, b"\x1b[6~");
        let ctrl_left = shortcut(
            Mods {
                ctrl: true,
                ..Mods::default()
            },
            KeyCode::Named(Key::Left),
        );
        assert_eq!(encode(&[ctrl_left], "", false).bytes, b"\x1bb");
    }

    #[test]
    fn ctrl_c_copies_a_selection_on_windows_only() {
        let ctrl_c = || {
            shortcut(
                Mods {
                    ctrl: true,
                    ..Mods::default()
                },
                KeyCode::Char('c'),
            )
        };
        assert_eq!(encode(&[ctrl_c()], "", false).bytes, vec![3]);
        if cfg!(windows) {
            let out = encode(&[ctrl_c()], "", true);
            assert!(out.copy);
            assert!(out.bytes.is_empty());
        } else {
            assert_eq!(encode(&[ctrl_c()], "", true).bytes, vec![3]);
        }
    }

    #[test]
    fn command_c_copies_only_with_a_selection() {
        let cmd_c = shortcut(
            Mods {
                cmd: true,
                ..Mods::default()
            },
            KeyCode::Char('c'),
        );
        assert!(encode(&[cmd_c], "", true).copy);
        assert!(!encode(&[cmd_c], "", false).copy);
        assert!(encode(&[cmd_c], "", true).bytes.is_empty());
    }

    #[test]
    fn ctrl_v_pastes_on_windows_and_ctrl_shift_v_on_non_apple() {
        let ctrl_v = shortcut(
            Mods {
                ctrl: true,
                ..Mods::default()
            },
            KeyCode::Char('v'),
        );
        let ctrl_shift_v = shortcut(
            Mods {
                ctrl: true,
                shift: true,
                ..Mods::default()
            },
            KeyCode::Char('v'),
        );
        if cfg!(windows) {
            let out = encode(&[ctrl_v], "", false);
            assert!(out.paste);
            assert!(out.bytes.is_empty());
        } else {
            let out = encode(&[ctrl_v], "", false);
            assert!(!out.paste);
            assert_eq!(out.bytes, vec![0x16]);
        }
        if !is_apple() {
            let out = encode(&[ctrl_shift_v], "", false);
            assert!(out.paste);
            assert!(out.bytes.is_empty());
        }
    }

    #[test]
    fn a_paste_shortcut_sends_the_clipboard_text_only_once() {
        let ctrl_v = shortcut(
            Mods {
                ctrl: true,
                ..Mods::default()
            },
            KeyCode::Char('v'),
        );
        let shift_insert = shortcut(
            Mods {
                shift: true,
                ..Mods::default()
            },
            KeyCode::Named(Key::Insert),
        );
        if is_apple() {
            // Command + V: the text is the paste, the clipboard is not read here.
            let cmd_v = shortcut(
                Mods {
                    cmd: true,
                    ..Mods::default()
                },
                KeyCode::Char('v'),
            );
            let out = encode(&[cmd_v], "abc", false);
            assert!(!out.paste);
            assert_eq!(out.bytes, b"abc");
            return;
        }
        // CPUI puts the clipboard into `text` for these shortcuts; the app must
        // not send that text as well as reading the clipboard itself.
        for key in [ctrl_v, shift_insert] {
            let out = encode(&[key], "abc", false);
            assert!(out.paste);
            assert!(
                out.bytes.is_empty(),
                "no stray bytes for {key:?}, got {:?}",
                out.bytes
            );
        }
    }
}
