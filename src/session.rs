//! One PTY-backed shell session: a portable-pty child, its writer, and a
//! vt100 parser fed by a reader thread that wakes the UI when output arrives.

use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use cpui::{Waker, t};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use vt100::Parser;

const SCROLLBACK_LINES: usize = 10_000;

struct TermState {
    parser: Parser,
    /// The last bytes read from the PTY, kept for diagnostics.
    raw_tail: Vec<u8>,
    /// Why reading the PTY stopped, if it was an error rather than EOF.
    error: Option<String>,
    /// The tail of an escape sequence split across reads, for query scanning.
    scan_tail: Vec<u8>,
}

impl TermState {
    fn new(rows: u16, cols: u16) -> TermState {
        TermState {
            parser: Parser::new(rows, cols, SCROLLBACK_LINES),
            raw_tail: Vec::new(),
            error: None,
            scan_tail: Vec::new(),
        }
    }

    fn record(&mut self, bytes: &[u8]) {
        self.raw_tail.extend_from_slice(bytes);
        if self.raw_tail.len() > 8192 {
            let excess = self.raw_tail.len() - 8192;
            self.raw_tail.drain(..excess);
        }
    }

    /// Answers the terminal queries in `bytes` that programs wait for, such as
    /// the cursor position report (`ESC[6n`) that ConPTY sends before showing
    /// a prompt. Without a reply the shell never draws anything on Windows.
    fn scan_queries(&mut self, bytes: &[u8]) -> Vec<u8> {
        let mut buf = std::mem::take(&mut self.scan_tail);
        buf.extend_from_slice(bytes);
        let mut replies = Vec::new();
        let mut i = 0;
        while i < buf.len() {
            if buf[i] != 0x1b {
                i += 1;
                continue;
            }
            if i + 1 >= buf.len() {
                self.scan_tail = vec![0x1b];
                return replies;
            }
            if buf[i + 1] != b'[' {
                i += 2;
                continue;
            }
            let body = &buf[i + 2..];
            let Some(end) = body.iter().position(|b| (0x40..=0x7e).contains(b)) else {
                // Incomplete sequence: keep it for the next read, but do not
                // grow without bound on malformed output.
                if body.len() <= 32 {
                    self.scan_tail = buf[i..].to_vec();
                }
                return replies;
            };
            let params = &body[..end];
            match (params, body[end]) {
                (b"6", b'n') => {
                    let (row, col) = self.parser.screen().cursor_position();
                    replies.extend_from_slice(format!("\x1b[{};{}R", row + 1, col + 1).as_bytes());
                }
                (b"5", b'n') => replies.extend_from_slice(b"\x1b[0n"),
                (b"", b'c') => replies.extend_from_slice(b"\x1b[?1;2c"),
                (b">", b'c') => replies.extend_from_slice(b"\x1b[>0;276;0c"),
                _ => {}
            }
            i += 2 + end + 1;
        }
        replies
    }
}

/// Lock the shared terminal state even if a previous holder panicked (for
/// example a parser panic caught in the reader thread), so drawing and input
/// never silently stop for the rest of the session.
fn lock_state(m: &Mutex<TermState>) -> std::sync::MutexGuard<'_, TermState> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct Session {
    master: Box<dyn MasterPty + Send>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    child: Box<dyn Child + Send + Sync>,
    shared: Arc<Mutex<TermState>>,
    alive: Arc<AtomicBool>,
    size: (u16, u16),
    exit_reported: bool,
}

impl Session {
    pub fn spawn(
        waker: Waker,
        cwd: &Path,
        command: Option<&str>,
        rows: u16,
        cols: u16,
    ) -> Result<Session, String> {
        Self::spawn_with(waker, cwd, command, None, rows, cols)
    }

    /// Spawns a shell in a PTY, optionally over SSH into `ssh_dest`.
    ///
    /// For an SSH session, `cwd` is a remote path: it is never passed to the
    /// local process's `cwd`, only quoted into the remote shell's startup line.
    pub fn spawn_ssh(
        waker: Waker,
        ssh_dest: &str,
        remote_dir: &Path,
        rows: u16,
        cols: u16,
    ) -> Result<Session, String> {
        Self::spawn_with(waker, remote_dir, None, Some(ssh_dest), rows, cols)
    }

    fn spawn_with(
        waker: Waker,
        cwd: &Path,
        command: Option<&str>,
        ssh_dest: Option<&str>,
        rows: u16,
        cols: u16,
    ) -> Result<Session, String> {
        let rows = rows.max(1);
        let cols = cols.max(1);
        let pty = native_pty_system();
        let pair = pty
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| t!("error-open-pty", error = e.to_string()).to_string())?;

        let mut cmd = if let Some(dest) = ssh_dest {
            let mut cmd = CommandBuilder::new("ssh");
            // Force a PTY and start a login shell in the chosen remote
            // directory, so the host's profile and PATH apply.
            cmd.arg("-t");
            cmd.arg(dest);
            let remote = crate::project::quote_remote_path(&cwd.to_string_lossy());
            let startup = format!("cd {remote} && exec ${{SHELL:-/bin/sh}} -l");
            cmd.arg(startup);
            cmd
        } else if cfg!(windows) {
            CommandBuilder::new_default_prog()
        } else {
            // The user's own shell, as a login shell, so ~/.profile and the rc
            // files that export PATH (fnm, nvm, Homebrew, ...) all apply.
            let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_string());
            let mut cmd = CommandBuilder::new(shell);
            cmd.arg("-l");
            cmd
        };
        if ssh_dest.is_none() {
            cmd.cwd(cwd);
        }
        #[cfg(windows)]
        if let Some(path) = crate::shell_env::windows_path() {
            cmd.env("PATH", &path);
            // The registry PATH has the fnm binary but not the node it
            // manages; `fnm env` makes npm and `fnm use` work like in a shell
            // that loaded fnm.
            for (name, value) in crate::shell_env::fnm_env(&path) {
                cmd.env(name, value);
            }
        }
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.env("TERM_PROGRAM", "terminal");

        let child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| t!("error-spawn-shell", error = e.to_string()).to_string())?;
        drop(pair.slave);
        let master = pair.master;

        let mut writer = master
            .take_writer()
            .map_err(|e| t!("error-pty-writer", error = e.to_string()).to_string())?;
        let mut reader = master
            .try_clone_reader()
            .map_err(|e| t!("error-pty-reader", error = e.to_string()).to_string())?;

        // Type the command into the fresh shell, so the prompt stays usable
        // after it finishes.
        if let Some(command) = command {
            let _ = writer.write_all(command.as_bytes());
            let _ = writer.write_all(b"\r");
            let _ = writer.flush();
        }

        let shared = Arc::new(Mutex::new(TermState::new(rows, cols)));
        let alive = Arc::new(AtomicBool::new(true));
        let writer = Arc::new(Mutex::new(writer));
        let reader_writer = Arc::clone(&writer);
        let reader_shared = Arc::clone(&shared);
        let reader_alive = Arc::clone(&alive);
        std::thread::Builder::new()
            .name("terminal-pty-reader".into())
            .spawn(move || {
                let mut buf = [0u8; 16 * 1024];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) => break,
                        Err(error) => {
                            let mut state = lock_state(&reader_shared);
                            state.error = Some(error.to_string());
                            break;
                        }
                        Ok(n) => {
                            let replies = {
                                let mut state = lock_state(&reader_shared);
                                let parser = &mut state.parser;
                                let _ =
                                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                        parser.process(&buf[..n]);
                                    }));
                                state.record(&buf[..n]);
                                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                    state.scan_queries(&buf[..n])
                                }))
                                .unwrap_or_default()
                            };
                            if !replies.is_empty()
                                && let Ok(mut writer) = reader_writer.lock()
                            {
                                let _ = writer.write_all(&replies);
                                let _ = writer.flush();
                            }
                            waker.wake();
                        }
                    }
                }
                reader_alive.store(false, Ordering::Relaxed);
                waker.wake();
            })
            .map_err(|e| t!("error-reader-thread", error = e.to_string()).to_string())?;

        Ok(Session {
            master,
            writer,
            child,
            shared,
            alive,
            size: (rows, cols),
            exit_reported: false,
        })
    }

    pub fn write(&self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        if let Ok(mut writer) = self.writer.lock() {
            let _ = writer.write_all(bytes);
            let _ = writer.flush();
        }
    }

    pub fn resize(&mut self, rows: u16, cols: u16) {
        let rows = rows.clamp(2, 1000);
        let cols = cols.clamp(8, 2000);
        if self.size == (rows, cols) {
            return;
        }
        self.size = (rows, cols);
        {
            let mut state = lock_state(&self.shared);
            let parser = &mut state.parser;
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                parser.set_size(rows, cols);
            }));
        }
        let _ = self.master.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        });
    }

    pub fn screen_size(&self) -> Option<(u16, u16)> {
        self.with_parser(|p| p.screen().size())
    }

    /// Reads the terminal state under its lock: for drawing, or for moving
    /// through the scrollback.
    pub fn with_parser<R>(&self, f: impl FnOnce(&mut Parser) -> R) -> Option<R> {
        Some(lock_state(&self.shared)).map(|mut state| f(&mut state.parser))
    }

    /// Sets the scrollback offset, clamped to what is kept, and returns it.
    pub fn set_scrollback(&self, rows: usize) -> usize {
        self.with_parser(|p| {
            p.set_scrollback(rows);
            p.screen().scrollback()
        })
        .unwrap_or(0)
    }

    pub fn running(&self) -> bool {
        !self.exit_reported && self.alive.load(Ordering::Relaxed)
    }

    /// Why reading the PTY stopped early, if it did.
    pub fn read_error(&self) -> Option<String> {
        Some(lock_state(&self.shared)).and_then(|state| state.error.clone())
    }

    /// The last bytes the PTY sent, for diagnostics.
    #[allow(dead_code)]
    pub fn raw_tail(&self) -> Vec<u8> {
        lock_state(&self.shared).raw_tail.clone()
    }

    /// The exit status, once the child ended: `Some(Some(code))`, or
    /// `Some(None)` when the code is unknown. `None` while it runs.
    pub fn poll_exit(&mut self) -> Option<Option<i32>> {
        if self.exit_reported {
            return None;
        }
        match self.child.try_wait() {
            Ok(Some(status)) => {
                self.exit_reported = true;
                Some(Some(status.exit_code() as i32))
            }
            Ok(None) => {
                if !self.alive.load(Ordering::Relaxed) {
                    self.exit_reported = true;
                    Some(None)
                } else {
                    None
                }
            }
            Err(_) => {
                self.exit_reported = true;
                Some(None)
            }
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn a_command_runs_in_the_pty_and_its_output_reaches_the_screen() {
        let waker = Waker::new(|| {});
        let mut session =
            Session::spawn(waker, &std::env::temp_dir(), Some("echo hello-pty"), 24, 80)
                .expect("spawn a shell in a pty");
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let contents = session
                .with_parser(|p| p.screen().contents())
                .unwrap_or_default();
            if contents.contains("hello-pty") {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "the output never arrived: contents={contents:?} exit={:?} error={:?} raw={:?}",
                session.poll_exit(),
                session.read_error(),
                String::from_utf8_lossy(&session.raw_tail()),
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = session.poll_exit();
    }

    #[test]
    fn resizing_the_parser_changes_the_screen_size() {
        let waker = Waker::new(|| {});
        let mut session = Session::spawn(waker, &std::env::temp_dir(), Some("echo ok"), 24, 80)
            .expect("spawn a shell");
        session.resize(40, 132);
        assert_eq!(session.screen_size(), Some((40, 132)));
    }

    #[test]
    fn terminal_queries_are_answered() {
        let mut state = TermState::new(24, 80);
        assert_eq!(state.scan_queries(b"\x1b[6n"), b"\x1b[1;1R".to_vec());
        assert_eq!(
            state.scan_queries(b"\x1b[?25l\x1b[c"),
            b"\x1b[?1;2c".to_vec()
        );
        assert_eq!(state.scan_queries(b"\x1b["), Vec::<u8>::new());
        assert_eq!(state.scan_queries(b"6n"), b"\x1b[1;1R".to_vec());
        assert_eq!(state.scan_queries(b"\x1b[5n"), b"\x1b[0n".to_vec());
    }

    fn row_text(parser: &vt100::Parser, row: u16, cols: u16) -> String {
        (0..cols)
            .map(|col| {
                parser
                    .screen()
                    .cell(row, col)
                    .map(|cell| {
                        let contents = cell.contents();
                        if contents.is_empty() {
                            " ".to_string()
                        } else {
                            contents
                        }
                    })
                    .unwrap_or_else(|| " ".to_string())
            })
            .collect()
    }

    #[test]
    fn fullscreen_tui_rows_do_not_wrap_when_autowrap_is_off() {
        // pi's fullscreen renderer sends `CSI ? 7 l` and then writes rows
        // exactly `cols` wide. Treating the right margin as a wrap point shifts
        // every following row, which shows up as garbled overlapping text.
        let mut state = TermState::new(3, 10);
        let parser = &mut state.parser;
        parser.process(b"\x1b[?7labcdefghij\x1b[2;1H0123456789\x1b[3;1Hklmnopqrst");
        assert_eq!(row_text(parser, 0, 10), "abcdefghij");
        assert_eq!(row_text(parser, 1, 10), "0123456789");
        assert_eq!(row_text(parser, 2, 10), "klmnopqrst");
        assert_eq!(parser.screen().cursor_position(), (2, 9));
    }

    #[test]
    fn autowrap_off_overwrites_the_last_column() {
        let mut state = TermState::new(2, 10);
        let parser = &mut state.parser;
        parser.process(b"\x1b[?7labcdefghijkl");
        assert_eq!(row_text(parser, 0, 10), "abcdefghil");
        assert_eq!(row_text(parser, 1, 10), "          ");
    }

    #[test]
    fn a_full_line_leaves_the_cursor_on_the_last_column() {
        // A terminal keeps the cursor on the last column after a full line
        // (the wrap is pending, not taken). Programs such as agy rely on this
        // when they move the cursor with relative sequences and rewrite
        // fragments; leaving the column past the edge shifts every later
        // fragment onto the wrong row, which shows up as overlapping text.
        let mut state = TermState::new(3, 10);
        let parser = &mut state.parser;

        // LF keeps the column: the next character overwrites the last column
        // of the next row instead of wrapping onto a third row.
        parser.process(b"abcdefghij\nX");
        assert_eq!(row_text(parser, 0, 10), "abcdefghij");
        assert_eq!(row_text(parser, 1, 10), "         X");
        assert_eq!(row_text(parser, 2, 10), "          ");

        // CUB counts back from the last column.
        parser.process(b"\x1b[2J\x1b[Habcdefghij\x1b[1DZ");
        assert_eq!(row_text(parser, 0, 10), "abcdefghZj");

        // EL 0 after a full line clears the last column.
        parser.process(b"\x1b[2J\x1b[Habcdefghij\x1b[K");
        assert_eq!(row_text(parser, 0, 10), "abcdefghi ");
        assert_eq!(parser.screen().cursor_position(), (0, 9));
    }

    #[test]
    fn autowrap_off_keeps_the_cursor_on_the_last_column() {
        let mut state = TermState::new(2, 10);
        let parser = &mut state.parser;
        parser.process(b"\x1b[?7labcdefghij\x1b[K");
        assert_eq!(row_text(parser, 0, 10), "abcdefghi ");
        assert_eq!(parser.screen().cursor_position(), (0, 9));
        // A relative move starts from the last column, not one past it.
        parser.process(b"\x1b[?7labcdefghij\x1b[2DZ");
        assert_eq!(row_text(parser, 0, 10), "abcdefgZij");
    }

    #[test]
    fn autowrap_still_wraps_by_default() {
        let mut state = TermState::new(2, 10);
        let parser = &mut state.parser;
        parser.process(b"abcdefghijkl");
        assert_eq!(row_text(parser, 0, 10), "abcdefghij");
        assert_eq!(row_text(parser, 1, 10), "kl        ");
    }
}

#[cfg(test)]
mod narrow_resize_tests {
    use super::Session;

    #[test]
    fn repeated_narrow_resizes_keep_the_parser_usable() {
        let waker = cpui::Waker::new(|| {});
        let cwd = std::env::current_dir().unwrap();
        let Ok(mut session) = Session::spawn(waker, &cwd, None, 30, 100) else {
            return;
        };
        for cols in [30u16, 8, 6, 2, 4, 12, 60] {
            session.resize(24, cols);
            for _ in 0..4 {
                let _ = session.with_parser(|p| p.screen().contents());
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
        }
        session.write(b"echo NARROW_OK_42\r");
        let mut found = false;
        for _ in 0..50 {
            std::thread::sleep(std::time::Duration::from_millis(40));
            let text = session
                .with_parser(|p| p.screen().contents())
                .unwrap_or_default();
            if text.contains("NARROW_OK_42") {
                found = true;
                break;
            }
        }
        assert!(found, "shell must still respond after narrow resizes");
    }
}
