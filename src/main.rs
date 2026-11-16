mod app;
mod clipboard;
mod keys;
mod layout;
mod pane;
mod ui;

use std::io::{self, IsTerminal, Write};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use anyhow::{bail, Result};
use crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, supports_keyboard_enhancement, EnterAlternateScreen,
    LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::Rect;
use ratatui::Terminal;

use app::{App, AppEvent};

const HELP: &str = "\
dterm - a simple terminal multiplexer

USAGE: dterm [-h|--help] [-v|--version]

TABS
  Ctrl+T                 new tab
  Alt+1..9               go to tab N
  Ctrl+PgUp / Ctrl+PgDn  previous / next tab (also Alt+PgUp / Alt+PgDn)

PANES
  Ctrl+N                 split the focused pane (direction chosen automatically)
  Alt+R / Alt+D          split to the right / downwards
  Alt+Arrows             move focus between panes (continues into the next tab)
  Alt+Shift+Arrows       resize the focused pane
  Alt+Z                  zoom the focused pane (toggle)
  Alt+W                  close the focused pane

CLIPBOARD AND SCROLLBACK
  Mouse drag             select text (copied when the button is released)
  Ctrl+Shift+C           copy the selection
  Ctrl+Shift+V           paste the clipboard
  Shift+Insert           paste the primary selection
  Middle click           paste the primary selection
  Mouse wheel            scroll back
  Shift+PgUp / PgDn      scroll back half a page
  Shift+mouse            bypass dterm and use the host terminal's own selection

  Ctrl+Q                 quit
";

fn restore_terminal(keyboard_enhanced: bool) {
    let mut out = io::stdout();
    if keyboard_enhanced {
        let _ = execute!(out, PopKeyboardEnhancementFlags);
    }
    let _ = execute!(
        out,
        DisableBracketedPaste,
        DisableMouseCapture,
        LeaveAlternateScreen,
        crossterm::cursor::Show
    );
    let _ = disable_raw_mode();
    let _ = out.flush();
}

fn main() -> Result<()> {
    match std::env::args().nth(1).as_deref() {
        Some("-h") | Some("--help") => {
            print!("{HELP}");
            return Ok(());
        }
        Some("-v") | Some("-V") | Some("--version") => {
            println!("dterm v{}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Some(other) => bail!("unknown argument '{other}' (try --help)"),
        None => {}
    }
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        bail!("dterm must be run from a terminal");
    }

    enable_raw_mode()?;
    // Lets us tell Ctrl+Shift+C from Ctrl+C on terminals that support it.
    let keyboard_enhanced = supports_keyboard_enhancement().unwrap_or(false);
    let mut out = io::stdout();
    execute!(out, EnterAlternateScreen, EnableMouseCapture, EnableBracketedPaste)?;
    if keyboard_enhanced {
        execute!(
            out,
            PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
        )?;
    }
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal(keyboard_enhanced);
        default_hook(info);
    }));

    let result = run();
    restore_terminal(keyboard_enhanced);
    result
}

fn run() -> Result<()> {
    let mut terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;
    let size = terminal.size()?;

    // Bounded so a pane flooding output is throttled instead of eating memory.
    let (tx, rx) = mpsc::sync_channel::<AppEvent>(256);
    let mut app = App::new(tx.clone(), Rect::new(0, 0, size.width, size.height))?;

    thread::spawn(move || {
        while let Ok(ev) = event::read() {
            if tx.send(AppEvent::Input(ev)).is_err() {
                break;
            }
        }
    });

    while !app.quit {
        terminal.draw(|f| ui::draw(f, &mut app))?;

        let first = if app.has_message() {
            match rx.recv_timeout(Duration::from_millis(250)) {
                Ok(ev) => Some(ev),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => break,
            }
        } else {
            match rx.recv() {
                Ok(ev) => Some(ev),
                Err(_) => break,
            }
        };
        app.expire_message();
        if let Some(ev) = first {
            app.handle(ev);
            // Batch whatever else is already queued into the same frame.
            for _ in 0..1024 {
                match rx.try_recv() {
                    Ok(ev) => app.handle(ev),
                    Err(_) => break,
                }
            }
        }
    }
    Ok(())
}
