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

/// Rewrites cursor-movement CSI sequences that vt100 0.15 ignores into ones it
/// understands (btop, for one, positions everything with `CSI row;col f`).
/// Keeps state between calls since a sequence can be split across reads.
#[derive(Default)]
struct CsiFix {
    state: CsiState,
    /// Parameter/intermediate bytes of the CSI sequence being read.
    buf: Vec<u8>,
}

#[derive(Default, PartialEq)]
enum CsiState {
    #[default]
    Ground,
    Esc,
    Csi,
}

impl CsiFix {
    fn filter(&mut self, bytes: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(bytes.len() + 8);
        for &b in bytes {
            match self.state {
                CsiState::Ground => {
                    if b == 0x1b {
                        self.state = CsiState::Esc;
                    } else {
                        out.push(b);
                    }
                }
                CsiState::Esc => {
                    if b == b'[' {
                        self.state = CsiState::Csi;
                        self.buf.clear();
                    } else {
                        out.push(0x1b);
                        if b == 0x1b {
                            continue; // stay in Esc
                        }
                        out.push(b);
                        self.state = CsiState::Ground;
                    }
                }
                CsiState::Csi => {
                    if (0x20..=0x3f).contains(&b) && self.buf.len() < 256 {
                        self.buf.push(b);
                        continue;
                    }
                    if b == 0x1b {
                        // Aborted sequence; a new escape starts.
                        out.extend_from_slice(b"\x1b[");
                        out.extend_from_slice(&self.buf);
                        self.state = CsiState::Esc;
                        continue;
                    }
                    if b < 0x20 {
                        // C0 controls run immediately, mid-sequence.
                        out.push(b);
                        continue;
                    }
                    self.state = CsiState::Ground;
                    let plain = self.buf.iter().all(|c| c.is_ascii_digit() || *c == b';');
                    let (prefix, fin): (&[u8], u8) = match (plain, b) {
                        (true, b'f') => (b"", b'H'), // HVP -> CUP
                        (true, b'`') => (b"", b'G'), // HPA -> CHA
                        (true, b'a') => (b"", b'C'), // HPR -> CUF
                        (true, b'e') => (b"", b'B'), // VPR -> CUD
                        (true, b'E') => (b"\r", b'B'), // CNL -> CR + CUD
                        (true, b'F') => (b"\r", b'A'), // CPL -> CR + CUU
                        _ => (b"", b),
                    };
                    out.extend_from_slice(prefix);
                    out.extend_from_slice(b"\x1b[");
                    out.extend_from_slice(&self.buf);
                    out.push(fin);
                }
            }
        }
        // A dangling ESC or partial CSI stays in state for the next call.
        out
    }
}

pub struct Pane {
    pub parser: vt100::Parser,
    pub selection: Option<Selection>,
    pub rows: u16,
    pub cols: u16,
    csi_fix: CsiFix,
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
            csi_fix: CsiFix::default(),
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
        let fixed = self.csi_fix.filter(bytes);
        self.parser.process(&fixed);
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

#[cfg(test)]
mod tests {
    use super::CsiFix;

    #[test]
    fn hvp_becomes_cup_across_chunks() {
        let mut f = CsiFix::default();
        let mut out = f.filter(b"a\x1b[1");
        out.extend(f.filter(b"0;5fb\x1b[?25l\x1b[3E"));
        assert_eq!(out, b"a\x1b[10;5Hb\x1b[?25l\r\x1b[3B");
        let mut p = vt100::Parser::new(20, 20, 0);
        p.process(&CsiFix::default().filter(b"\x1b[3;4fX"));
        assert_eq!(p.screen().cell(2, 3).unwrap().contents(), "X");
    }
}
