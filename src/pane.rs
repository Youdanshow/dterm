//! A pane: one shell running on its own pty, plus the emulated screen.

use std::io::{ErrorKind, Read, Write};
use std::path::PathBuf;
use std::sync::mpsc::{self, Sender, SyncSender};
use std::thread;

use anyhow::Result;
use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};

use crate::app::AppEvent;
use crate::layout::PaneId;

const SCROLLBACK: usize = 10_000;

/// A stream selection in pane-local (row, col) cells.
#[derive(Clone, Copy, Debug)]
pub struct Selection {
    pub anchor: (u16, u16),
    pub head: (u16, u16),
}

impl Selection {
    pub fn ordered(&self) -> ((u16, u16), (u16, u16)) {
        if self.anchor <= self.head {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        }
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    pub fn contains(&self, row: u16, col: u16) -> bool {
        let (s, e) = self.ordered();
        (row, col) >= s && (row, col) <= e
    }
}

pub struct Pane {
    pub parser: vt100::Parser,
    pub selection: Option<Selection>,
    pub rows: u16,
    pub cols: u16,
    shell_name: String,
    input: Sender<Vec<u8>>,
    master: Option<Box<dyn MasterPty + Send>>,
    killer: Box<dyn ChildKiller + Send + Sync>,
    pid: Option<u32>,
}

impl Pane {
    pub fn spawn(
        id: PaneId,
        rows: u16,
        cols: u16,
        cwd: Option<PathBuf>,
        shell: &str,
        events: SyncSender<AppEvent>,
    ) -> Result<Pane> {
        let (rows, cols) = (rows.max(1), cols.max(1));
        let pair = native_pty_system().openpty(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })?;

        let mut cmd = CommandBuilder::new(shell);
        if let Some(dir) = cwd.or_else(|| std::env::current_dir().ok()) {
            cmd.cwd(dir);
        }
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.env("DTERM", "1");
        let mut child = pair.slave.spawn_command(cmd)?;
        drop(pair.slave);
        let pid = child.process_id();
        let killer = child.clone_killer();

        // Close the pane when the shell exits. The end of the pty output is
        // not enough: a Windows pseudoconsole stays open after its shell dies.
        let exited = events.clone();
        thread::spawn(move || {
            let _ = child.wait();
            let _ = exited.send(AppEvent::Exit(id));
        });

        // pty -> app
        let mut reader = pair.master.try_clone_reader()?;
        thread::spawn(move || {
            let mut buf = [0u8; 16 * 1024];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        if events.send(AppEvent::Output(id, buf[..n].to_vec())).is_err() {
                            return;
                        }
                    }
                    Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
            let _ = events.send(AppEvent::Exit(id));
        });

        // app -> pty, on its own thread so a slow reader never blocks the UI
        let mut writer = pair.master.take_writer()?;
        let (input, input_rx) = mpsc::channel::<Vec<u8>>();
        thread::spawn(move || {
            while let Ok(bytes) = input_rx.recv() {
                if writer.write_all(&bytes).is_err() || writer.flush().is_err() {
                    break;
                }
            }
        });

        let shell_name = shell.rsplit(['/', '\\']).next().unwrap_or(shell);
        let shell_name = shell_name.strip_suffix(".exe").unwrap_or(shell_name).to_string();
        Ok(Pane {
            parser: vt100::Parser::new(rows, cols, SCROLLBACK),
            selection: None,
            rows,
            cols,
            shell_name,
            input,
            master: Some(pair.master),
            killer,
            pid,
        })
    }

    pub fn write(&self, bytes: &[u8]) {
        if !bytes.is_empty() {
            let _ = self.input.send(bytes.to_vec());
        }
    }

    /// Feed program output into the emulator.
    pub fn process(&mut self, bytes: &[u8]) {
        self.parser.process(bytes);
        self.answer_queries(bytes);
    }

    /// Reply to the terminal status queries some programs block on.
    fn answer_queries(&self, bytes: &[u8]) {
        let mut i = 0;
        while i + 2 < bytes.len() {
            if bytes[i] != 0x1b || bytes[i + 1] != b'[' {
                i += 1;
                continue;
            }
            let rest = &bytes[i + 2..];
            if rest.starts_with(b"6n") {
                let (row, col) = self.parser.screen().cursor_position();
                self.write(format!("\x1b[{};{}R", row + 1, col + 1).as_bytes());
            } else if rest.starts_with(b"5n") {
                self.write(b"\x1b[0n");
            } else if rest.starts_with(b"c") || rest.starts_with(b"0c") {
                self.write(b"\x1b[?1;2c");
            } else if rest.starts_with(b">c") || rest.starts_with(b">0c") {
                self.write(b"\x1b[>0;10;1c");
            }
            i += 2;
        }
    }

    pub fn resize(&mut self, rows: u16, cols: u16) {
        if rows == 0 || cols == 0 || (rows == self.rows && cols == self.cols) {
            return;
        }
        self.rows = rows;
        self.cols = cols;
        self.selection = None;
        self.parser.set_size(rows, cols);
        if let Some(master) = &self.master {
            let _ = master.resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            });
        }
    }

    pub fn scrollback(&self) -> usize {
        self.parser.screen().scrollback()
    }

    /// Scroll the view; positive goes back in history.
    pub fn scroll(&mut self, delta: i32) {
        let cur = self.scrollback() as i64;
        let next = (cur + delta as i64).max(0) as usize;
        self.parser.set_scrollback(next);
        self.selection = None;
    }

    pub fn scroll_to_bottom(&mut self) {
        if self.scrollback() != 0 {
            self.parser.set_scrollback(0);
        }
    }

    pub fn selected_text(&self) -> Option<String> {
        let sel = self.selection.filter(|s| !s.is_empty())?;
        let ((sr, sc), (er, ec)) = sel.ordered();
        let text = self.parser.screen().contents_between(sr, sc, er, ec + 1);
        (!text.is_empty()).then_some(text)
    }

    pub fn title(&self) -> String {
        let t = self.parser.screen().title();
        if t.is_empty() {
            self.shell_name.clone()
        } else {
            t.to_string()
        }
    }

    /// Working directory of the shell, so new panes can open in the same place.
    /// Only known on Linux; elsewhere new panes open in dterm's own directory.
    pub fn cwd(&self) -> Option<PathBuf> {
        if cfg!(target_os = "linux") {
            std::fs::read_link(format!("/proc/{}/cwd", self.pid?)).ok()
        } else {
            None
        }
    }
}

impl Drop for Pane {
    fn drop(&mut self) {
        let _ = self.killer.kill();
        // Closing a Windows pseudoconsole can block until its output has been
        // drained, so never do it on the UI thread.
        if let Some(master) = self.master.take() {
            thread::spawn(move || drop(master));
        }
    }
}
