//! One PTY-backed shell session: a portable-pty child, its writer, and a
//! vt100 parser fed by a reader thread that wakes the UI when output arrives.

use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use cpui::Waker;
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use vt100::Parser;

const SCROLLBACK_LINES: usize = 10_000;

struct TermState {
    parser: Parser,
    /// The last bytes read from the PTY, kept for diagnostics.
    raw_tail: Vec<u8>,
    /// Why reading the PTY stopped, if it was an error rather than EOF.
    error: Option<String>,
}

pub struct Session {
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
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
            .map_err(|e| format!("无法创建伪终端：{e}"))?;

        let mut cmd = if cfg!(windows) {
            CommandBuilder::new_default_prog()
        } else {
            let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_string());
            let mut cmd = CommandBuilder::new(shell);
            cmd.arg("-l");
            cmd
        };
        cmd.cwd(cwd);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.env("TERM_PROGRAM", "cpterm");

        let child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| format!("无法启动 shell：{e}"))?;
        drop(pair.slave);
        let master = pair.master;

        let mut writer = master
            .take_writer()
            .map_err(|e| format!("无法写入伪终端：{e}"))?;
        let mut reader = master
            .try_clone_reader()
            .map_err(|e| format!("无法读取伪终端：{e}"))?;

        // Type the command into the fresh shell, so the prompt stays usable
        // after it finishes.
        if let Some(command) = command {
            let _ = writer.write_all(command.as_bytes());
            let _ = writer.write_all(b"\r");
            let _ = writer.flush();
        }

        let shared = Arc::new(Mutex::new(TermState {
            parser: Parser::new(rows, cols, SCROLLBACK_LINES),
            raw_tail: Vec::new(),
            error: None,
        }));
        let alive = Arc::new(AtomicBool::new(true));
        let reader_shared = Arc::clone(&shared);
        let reader_alive = Arc::clone(&alive);
        std::thread::Builder::new()
            .name("cpterm-pty-reader".into())
            .spawn(move || {
                let mut buf = [0u8; 16 * 1024];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) => break,
                        Err(error) => {
                            if let Ok(mut state) = reader_shared.lock() {
                                state.error = Some(error.to_string());
                            }
                            break;
                        }
                        Ok(n) => {
                            if let Ok(mut state) = reader_shared.lock() {
                                state.raw_tail.extend_from_slice(&buf[..n]);
                                if state.raw_tail.len() > 8192 {
                                    let excess = state.raw_tail.len() - 8192;
                                    state.raw_tail.drain(..excess);
                                }
                                state.parser.process(&buf[..n]);
                            }
                            waker.wake();
                        }
                    }
                }
                reader_alive.store(false, Ordering::Relaxed);
                waker.wake();
            })
            .map_err(|e| format!("无法启动终端读取线程：{e}"))?;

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

    pub fn write(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let _ = self.writer.write_all(bytes);
        let _ = self.writer.flush();
    }

    pub fn resize(&mut self, rows: u16, cols: u16) {
        let rows = rows.max(1);
        let cols = cols.max(1);
        if self.size == (rows, cols) {
            return;
        }
        self.size = (rows, cols);
        if let Ok(mut state) = self.shared.lock() {
            state.parser.set_size(rows, cols);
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
        self.shared
            .lock()
            .ok()
            .map(|mut state| f(&mut state.parser))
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
        self.shared
            .lock()
            .ok()
            .and_then(|state| state.error.clone())
    }

    /// The last bytes the PTY sent, for diagnostics.
    #[allow(dead_code)]
    pub fn raw_tail(&self) -> Vec<u8> {
        self.shared
            .lock()
            .map(|state| state.raw_tail.clone())
            .unwrap_or_default()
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
}
