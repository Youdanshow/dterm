//! Application state: tabs, panes, focus, and input handling.

use std::collections::HashMap;
use std::sync::mpsc::SyncSender;
use std::time::{Duration, Instant};

use anyhow::Result;
use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::Rect;
use vt100::MouseProtocolMode;

use crate::clipboard;
use crate::keys::{encode_key, encode_mouse};
use crate::layout::{neighbor, Dir, Direction, Node, PaneId};
use crate::pane::{Pane, Selection};

pub enum AppEvent {
    Input(Event),
    Output(PaneId, Vec<u8>),
    Exit(PaneId),
}

/// Where a pane is drawn on screen.
#[derive(Clone, Copy)]
pub struct PaneRect {
    pub id: PaneId,
    /// Area including the frame.
    pub outer: Rect,
    /// Area of the terminal contents.
    pub inner: Rect,
    pub framed: bool,
}

pub struct Tab {
    pub root: Node,
    pub focus: PaneId,
    pub zoomed: bool,
    pub rects: Vec<PaneRect>,
}

impl Tab {
    fn compute_rects(&self, area: Rect) -> Vec<PaneRect> {
        if self.zoomed || self.root.is_leaf() {
            return vec![PaneRect {
                id: self.focus,
                outer: area,
                inner: area,
                framed: false,
            }];
        }
        let mut raw = Vec::new();
        self.root.layout(area, &mut raw);
        raw.into_iter()
            .map(|(id, r)| PaneRect {
                id,
                outer: r,
                inner: Rect::new(
                    r.x + 1,
                    r.y + 1,
                    r.width.saturating_sub(2),
                    r.height.saturating_sub(2),
                ),
                framed: true,
            })
            .collect()
    }

    /// Remove a pane from the tree. Returns true when the tab is now empty.
    fn remove(&mut self, id: PaneId) -> bool {
        let root = std::mem::replace(&mut self.root, Node::Leaf(id));
        match root.remove(id) {
            Some(n) => {
                self.root = n;
                if self.focus == id {
                    self.focus = self.root.first();
                }
                self.zoomed = false;
                false
            }
            None => true,
        }
    }
}

/// What the mouse is doing between a button press and its release.
enum Drag {
    None,
    Select(PaneId),
    Forward(PaneId),
}

pub struct App {
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub panes: HashMap<PaneId, Pane>,
    pub quit: bool,
    /// Clickable tab labels: (start column, end column, tab index).
    pub tab_hits: Vec<(u16, u16, usize)>,
    message: Option<(String, Instant)>,
    area: Rect,
    next_id: PaneId,
    shell: String,
    tx: SyncSender<AppEvent>,
    drag: Drag,
}

/// The shell to run in panes: $DTERM_SHELL if set, else $SHELL (or /bin/sh)
/// on Unix, and PowerShell (or %COMSPEC%, or cmd.exe) on Windows.
fn default_shell() -> String {
    let var = |name: &str| std::env::var(name).ok().filter(|s| !s.is_empty());
    if let Some(shell) = var("DTERM_SHELL") {
        return shell;
    }
    if cfg!(windows) {
        let on_path = |exe: &str| {
            std::env::var_os("PATH")
                .is_some_and(|p| std::env::split_paths(&p).any(|dir| dir.join(exe).is_file()))
        };
        ["pwsh.exe", "powershell.exe"]
            .into_iter()
            .find(|exe| on_path(exe))
            .map(String::from)
            .or_else(|| var("COMSPEC"))
            .unwrap_or_else(|| "cmd.exe".into())
    } else {
        var("SHELL").unwrap_or_else(|| "/bin/sh".into())
    }
}

impl App {
    pub fn new(tx: SyncSender<AppEvent>, area: Rect) -> Result<App> {
        let shell = default_shell();
        let mut app = App {
            tabs: Vec::new(),
            active: 0,
            panes: HashMap::new(),
            quit: false,
            tab_hits: Vec::new(),
            message: None,
            area,
            next_id: 1,
            shell,
            tx,
            drag: Drag::None,
        };
        app.new_tab()?;
        Ok(app)
    }

    /// Screen area available to panes (between the tab bar and the status bar).
    fn pane_area(&self) -> Rect {
        Rect::new(
            self.area.x,
            self.area.y + 1,
            self.area.width,
            self.area.height.saturating_sub(2),
        )
    }

    /// Recompute the active tab's geometry and resize its panes to match.
    pub fn relayout(&mut self, full: Rect) {
        self.area = full;
        let area = self.pane_area();
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        tab.rects = tab.compute_rects(area);
        for r in &tab.rects {
            if let Some(p) = self.panes.get_mut(&r.id) {
                p.resize(r.inner.height, r.inner.width);
            }
        }
    }

    pub fn focused(&self) -> Option<&Pane> {
        self.panes.get(&self.tabs.get(self.active)?.focus)
    }

    fn focused_mut(&mut self) -> Option<&mut Pane> {
        let id = self.tabs.get(self.active)?.focus;
        self.panes.get_mut(&id)
    }

    pub fn message(&self) -> Option<&str> {
        self.message
            .as_ref()
            .filter(|(_, t)| t.elapsed() < Duration::from_secs(2))
            .map(|(m, _)| m.as_str())
    }

    pub fn has_message(&self) -> bool {
        self.message.is_some()
    }

    pub fn expire_message(&mut self) {
        if self.message().is_none() {
            self.message = None;
        }
    }

    fn notify(&mut self, msg: impl Into<String>) {
        self.message = Some((msg.into(), Instant::now()));
    }

    // ----- tabs and panes -------------------------------------------------

    fn new_tab(&mut self) -> Result<()> {
        let area = self.pane_area();
        let cwd = self.focused().and_then(|p| p.cwd());
        let id = self.next_id;
        let pane = Pane::spawn(id, area.height, area.width, cwd, &self.shell, self.tx.clone())?;
        self.next_id += 1;
        self.panes.insert(id, pane);
        self.tabs.push(Tab {
            root: Node::Leaf(id),
            focus: id,
            zoomed: false,
            rects: Vec::new(),
        });
        self.active = self.tabs.len() - 1;
        Ok(())
    }

    /// Split the focused pane. With `dir == None` the pane is cut along its
    /// longest side, so repeated splits tile the screen evenly.
    fn split(&mut self, dir: Option<Dir>) {
        let area = self.pane_area();
        let cwd = self.focused().and_then(|p| p.cwd());
        let id = self.next_id;
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        tab.zoomed = false;
        let focus = tab.focus;
        let Some(outer) = tab
            .compute_rects(area)
            .iter()
            .find(|r| r.id == focus)
            .map(|r| r.outer)
        else {
            return;
        };

        // Terminal cells are roughly twice as tall as they are wide.
        let auto = if outer.width as f32 >= outer.height as f32 * 2.2 {
            Dir::Horizontal
        } else {
            Dir::Vertical
        };
        let fits = |d: Dir| match d {
            Dir::Horizontal => outer.width >= 16,
            Dir::Vertical => outer.height >= 8,
        };
        let other = |d: Dir| match d {
            Dir::Horizontal => Dir::Vertical,
            Dir::Vertical => Dir::Horizontal,
        };
        let dir = match dir {
            Some(d) if fits(d) => d,
            None if fits(auto) => auto,
            None if fits(other(auto)) => other(auto),
            _ => {
                self.notify("Pane is too small to split");
                return;
            }
        };

        tab.root.split(focus, id, dir);
        let inner = tab
            .compute_rects(area)
            .iter()
            .find(|r| r.id == id)
            .map(|r| r.inner)
            .unwrap_or(area);
        match Pane::spawn(id, inner.height, inner.width, cwd, &self.shell, self.tx.clone()) {
            Ok(pane) => {
                self.next_id += 1;
                self.panes.insert(id, pane);
                tab.focus = id;
            }
            Err(e) => {
                tab.remove(id);
                tab.focus = focus;
                self.notify(format!("Cannot open pane: {e}"));
            }
        }
    }

    fn close_pane(&mut self, id: PaneId) {
        if self.panes.remove(&id).is_none() {
            return;
        }
        let Some(idx) = self.tabs.iter().position(|t| t.root.contains(id)) else {
            return;
        };
        if self.tabs[idx].remove(id) {
            self.tabs.remove(idx);
            if self.tabs.is_empty() {
                self.quit = true;
                return;
            }
            if idx < self.active {
                self.active -= 1;
            }
            self.active = self.active.min(self.tabs.len() - 1);
        }
    }

    fn select_tab(&mut self, idx: usize) {
        if idx < self.tabs.len() {
            self.active = idx;
            self.drag = Drag::None;
        }
    }

    fn cycle_tab(&mut self, forward: bool) {
        let n = self.tabs.len();
        if n > 1 {
            self.select_tab(if forward {
                (self.active + 1) % n
            } else {
                (self.active + n - 1) % n
            });
        }
    }

    fn focus_direction(&mut self, direction: Direction) {
        let area = self.pane_area();
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        let mut rects = Vec::new();
        tab.root.layout(area, &mut rects);
        if let Some(id) = neighbor(&rects, tab.focus, direction) {
            tab.focus = id;
            tab.zoomed = false;
            return;
        }
        // At the edge of the tab: carry on into the neighbouring tab.
        match direction {
            Direction::Left if self.active > 0 => self.select_tab(self.active - 1),
            Direction::Right if self.active + 1 < self.tabs.len() => {
                self.select_tab(self.active + 1)
            }
            _ => {}
        }
    }

    fn resize_direction(&mut self, direction: Direction) {
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        let (dir, delta) = match direction {
            Direction::Left => (Dir::Horizontal, -0.05),
            Direction::Right => (Dir::Horizontal, 0.05),
            Direction::Up => (Dir::Vertical, -0.05),
            Direction::Down => (Dir::Vertical, 0.05),
        };
        tab.root.resize(tab.focus, dir, delta);
    }

    // ----- clipboard ------------------------------------------------------

    fn copy_selection(&mut self) {
        if let Some(text) = self.focused().and_then(|p| p.selected_text()) {
            clipboard::copy(&text);
            self.notify(format!("Copied {} characters", text.chars().count()));
        }
    }

    pub fn paste(&mut self, text: &str) {
        let Some(pane) = self.focused_mut() else {
            return;
        };
        pane.selection = None;
        pane.scroll_to_bottom();
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        if pane.parser.screen().bracketed_paste() {
            let text = text.replace("\x1b[201~", "");
            pane.write(format!("\x1b[200~{text}\x1b[201~").as_bytes());
        } else {
            pane.write(text.as_bytes());
        }
    }

    fn paste_from_system(&mut self, primary: bool) {
        match clipboard::paste(primary) {
            Some(text) => self.paste(&text),
            None => self.notify("Clipboard is empty or unavailable"),
        }
    }

    // ----- events ---------------------------------------------------------

    pub fn handle(&mut self, ev: AppEvent) {
        match ev {
            AppEvent::Output(id, bytes) => {
                if let Some(p) = self.panes.get_mut(&id) {
                    p.process(&bytes);
                }
            }
            AppEvent::Exit(id) => self.close_pane(id),
            AppEvent::Input(Event::Key(key)) => self.on_key(key),
            AppEvent::Input(Event::Mouse(m)) => self.on_mouse(m),
            AppEvent::Input(Event::Paste(text)) => self.paste(&text),
            AppEvent::Input(_) => {}
        }
    }

    fn on_key(&mut self, key: KeyEvent) {
        if key.kind == KeyEventKind::Release {
            return;
        }
        const CTRL: KeyModifiers = KeyModifiers::CONTROL;
        const ALT: KeyModifiers = KeyModifiers::ALT;
        const SHIFT: KeyModifiers = KeyModifiers::SHIFT;
        let m = key.modifiers & (CTRL | ALT | SHIFT);
        let arrow = |code: KeyCode| match code {
            KeyCode::Left => Some(Direction::Left),
            KeyCode::Right => Some(Direction::Right),
            KeyCode::Up => Some(Direction::Up),
            KeyCode::Down => Some(Direction::Down),
            _ => None,
        };

        match key.code {
            // Clipboard
            KeyCode::Char(c) if m == CTRL | SHIFT && c.eq_ignore_ascii_case(&'c') => {
                self.copy_selection()
            }
            KeyCode::Char(c) if m == CTRL | SHIFT && c.eq_ignore_ascii_case(&'v') => {
                self.paste_from_system(false)
            }
            KeyCode::Insert if m == SHIFT => self.paste_from_system(true),

            // Tabs and panes
            KeyCode::Char('t') if m == CTRL => {
                if let Err(e) = self.new_tab() {
                    self.notify(format!("Cannot open tab: {e}"));
                }
            }
            KeyCode::Char('n') if m == CTRL => self.split(None),
            KeyCode::Char('r') if m == ALT => self.split(Some(Dir::Horizontal)),
            KeyCode::Char('d') if m == ALT => self.split(Some(Dir::Vertical)),
            KeyCode::Char('w') if m == ALT => {
                if let Some(id) = self.tabs.get(self.active).map(|t| t.focus) {
                    self.close_pane(id);
                }
            }
            KeyCode::Char('z') if m == ALT => {
                if let Some(tab) = self.tabs.get_mut(self.active) {
                    tab.zoomed = !tab.zoomed && !tab.root.is_leaf();
                }
            }
            KeyCode::Char('q') if m == CTRL => self.quit = true,
            KeyCode::Char(c @ '1'..='9') if m == ALT => self.select_tab(c as usize - '1' as usize),
            KeyCode::PageUp if m == CTRL || m == ALT => self.cycle_tab(false),
            KeyCode::PageDown if m == CTRL || m == ALT => self.cycle_tab(true),

            // Focus and resize
            code if m == ALT && arrow(code).is_some() => {
                self.focus_direction(arrow(code).unwrap())
            }
            code if m == ALT | SHIFT && arrow(code).is_some() => {
                self.resize_direction(arrow(code).unwrap())
            }

            // Scrollback
            KeyCode::PageUp if m == SHIFT => {
                if let Some(p) = self.focused_mut() {
                    p.scroll((p.rows / 2).max(1) as i32);
                }
            }
            KeyCode::PageDown if m == SHIFT => {
                if let Some(p) = self.focused_mut() {
                    p.scroll(-((p.rows / 2).max(1) as i32));
                }
            }

            // Everything else goes to the shell
            _ => {
                if let Some(pane) = self.focused_mut() {
                    let app_cursor = pane.parser.screen().application_cursor();
                    if let Some(bytes) = encode_key(&key, app_cursor) {
                        pane.selection = None;
                        pane.scroll_to_bottom();
                        pane.write(&bytes);
                    }
                }
            }
        }
    }

    fn rect_of(&self, id: PaneId) -> Option<PaneRect> {
        self.tabs
            .get(self.active)?
            .rects
            .iter()
            .find(|r| r.id == id)
            .copied()
    }

    fn rect_at(&self, x: u16, y: u16) -> Option<PaneRect> {
        self.tabs
            .get(self.active)?
            .rects
            .iter()
            .find(|r| {
                x >= r.outer.x && x < r.outer.right() && y >= r.outer.y && y < r.outer.bottom()
            })
            .copied()
    }

    /// Pane-local (row, col) for a screen position, clamped into the pane.
    fn local(r: &PaneRect, x: u16, y: u16) -> (u16, u16) {
        let col = x.clamp(r.inner.x, r.inner.right().saturating_sub(1).max(r.inner.x)) - r.inner.x;
        let row = y.clamp(r.inner.y, r.inner.bottom().saturating_sub(1).max(r.inner.y)) - r.inner.y;
        (row, col)
    }

    fn forward_mouse(&mut self, r: &PaneRect, ev: &MouseEvent) {
        let (row, col) = Self::local(r, ev.column, ev.row);
        if let Some(pane) = self.panes.get(&r.id) {
            let screen = pane.parser.screen();
            if let Some(bytes) = encode_mouse(
                ev,
                col,
                row,
                screen.mouse_protocol_mode(),
                screen.mouse_protocol_encoding(),
            ) {
                pane.write(&bytes);
            }
        }
    }

    fn wants_mouse(&self, id: PaneId, ev: &MouseEvent) -> bool {
        !ev.modifiers.contains(KeyModifiers::SHIFT)
            && self.panes.get(&id).is_some_and(|p| {
                p.scrollback() == 0
                    && p.parser.screen().mouse_protocol_mode() != MouseProtocolMode::None
            })
    }

    fn on_mouse(&mut self, ev: MouseEvent) {
        let (x, y) = (ev.column, ev.row);
        match ev.kind {
            MouseEventKind::Down(button) => {
                self.drag = Drag::None;
                if y == self.area.y {
                    if button == MouseButton::Left {
                        if let Some(&(_, _, idx)) =
                            self.tab_hits.iter().find(|(a, b, _)| x >= *a && x < *b)
                        {
                            self.select_tab(idx);
                        }
                    }
                    return;
                }
                let Some(r) = self.rect_at(x, y) else { return };
                if let Some(tab) = self.tabs.get_mut(self.active) {
                    if tab.focus != r.id {
                        if let Some(p) = self.panes.get_mut(&tab.focus) {
                            p.selection = None;
                        }
                        tab.focus = r.id;
                    }
                }
                if self.wants_mouse(r.id, &ev) {
                    self.forward_mouse(&r, &ev);
                    self.drag = Drag::Forward(r.id);
                    return;
                }
                match button {
                    MouseButton::Left => {
                        let pos = Self::local(&r, x, y);
                        if let Some(p) = self.panes.get_mut(&r.id) {
                            p.selection = Some(Selection {
                                anchor: pos,
                                head: pos,
                            });
                        }
                        self.drag = Drag::Select(r.id);
                    }
                    MouseButton::Middle => self.paste_from_system(true),
                    MouseButton::Right => {}
                }
            }
            MouseEventKind::Drag(_) => match self.drag {
                Drag::Select(id) => {
                    if let Some(r) = self.rect_of(id) {
                        let pos = Self::local(&r, x, y);
                        if let Some(sel) = self.panes.get_mut(&id).and_then(|p| p.selection.as_mut())
                        {
                            sel.head = pos;
                        }
                    }
                }
                Drag::Forward(id) => {
                    if let Some(r) = self.rect_of(id) {
                        self.forward_mouse(&r, &ev);
                    }
                }
                Drag::None => {}
            },
            MouseEventKind::Up(_) => match std::mem::replace(&mut self.drag, Drag::None) {
                Drag::Select(id) => {
                    let empty = self
                        .panes
                        .get(&id)
                        .and_then(|p| p.selection)
                        .is_none_or(|s| s.is_empty());
                    if empty {
                        if let Some(p) = self.panes.get_mut(&id) {
                            p.selection = None;
                        }
                    } else {
                        // Copy on select, like most terminals' primary selection.
                        self.copy_selection();
                    }
                }
                Drag::Forward(id) => {
                    if let Some(r) = self.rect_of(id) {
                        self.forward_mouse(&r, &ev);
                    }
                }
                Drag::None => {}
            },
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                let up = ev.kind == MouseEventKind::ScrollUp;
                let Some(r) = self.rect_at(x, y) else { return };
                if self.wants_mouse(r.id, &ev) {
                    self.forward_mouse(&r, &ev);
                } else if let Some(p) = self.panes.get_mut(&r.id) {
                    if p.parser.screen().alternate_screen() {
                        // Full-screen programs (less, man...) scroll with arrow keys.
                        let app = p.parser.screen().application_cursor();
                        let seq: &[u8] = match (up, app) {
                            (true, false) => b"\x1b[A",
                            (true, true) => b"\x1bOA",
                            (false, false) => b"\x1b[B",
                            (false, true) => b"\x1bOB",
                        };
                        p.write(&seq.repeat(3));
                    } else {
                        p.scroll(if up { 3 } else { -3 });
                    }
                }
            }
            MouseEventKind::Moved => {
                if let Some(r) = self.rect_at(x, y) {
                    if self.wants_mouse(r.id, &ev) {
                        self.forward_mouse(&r, &ev);
                    }
                }
            }
            _ => {}
        }
    }
}
