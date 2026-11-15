//! Rendering: tab bar, pane frames, terminal contents, status bar.

use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Paragraph};
use ratatui::Frame;

use crate::app::App;
use crate::pane::Pane;

const BAR_BG: Color = Color::Indexed(236);
const ACCENT: Color = Color::Green;

pub fn draw(f: &mut Frame, app: &mut App) {
    let area = f.area();
    app.relayout(area);
    if area.height < 3 || area.width < 4 || app.tabs.is_empty() {
        return;
    }

    draw_tab_bar(f, app, Rect::new(area.x, area.y, area.width, 1));
    draw_status_bar(f, app, Rect::new(area.x, area.bottom() - 1, area.width, 1));

    let tab = &app.tabs[app.active];
    for r in &tab.rects {
        let Some(pane) = app.panes.get(&r.id) else {
            continue;
        };
        let focused = r.id == tab.focus;
        if r.framed {
            let style = if focused {
                Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)
            } else {
                Style::new().fg(Color::DarkGray)
            };
            let mut title = format!(" {} ", truncate(&pane.title(), 40));
            if pane.scrollback() > 0 {
                title.push_str(&format!("[↑{}] ", pane.scrollback()));
            }
            let block = Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(style)
                .title(Line::from(title));
            f.render_widget(block, r.outer);
        }
        render_pane(f.buffer_mut(), r.inner, pane);

        if focused && pane.scrollback() == 0 && !pane.parser.screen().hide_cursor() {
            let (row, col) = pane.parser.screen().cursor_position();
            if row < r.inner.height && col < r.inner.width {
                f.set_cursor_position(Position::new(r.inner.x + col, r.inner.y + row));
            }
        }
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(max.saturating_sub(1)).collect();
        t.push('…');
        t
    }
}

fn draw_tab_bar(f: &mut Frame, app: &mut App, area: Rect) {
    let mut spans = vec![Span::styled(
        " dterm ",
        Style::new().fg(Color::Black).bg(ACCENT).add_modifier(Modifier::BOLD),
    )];
    let mut x = area.x + spans[0].width() as u16;
    let mut hits = Vec::new();
    for (i, tab) in app.tabs.iter().enumerate() {
        let title = app
            .panes
            .get(&tab.focus)
            .map(|p| p.title())
            .unwrap_or_default();
        let zoom = if tab.zoomed { " [Z]" } else { "" };
        let label = format!(" {} {}{} ", i + 1, truncate(&title, 24), zoom);
        let style = if i == app.active {
            Style::new().fg(Color::Black).bg(Color::White).add_modifier(Modifier::BOLD)
        } else {
            Style::new().fg(Color::Gray).bg(BAR_BG)
        };
        let span = Span::styled(label, style);
        let w = span.width() as u16;
        hits.push((x, x + w, i));
        x += w;
        spans.push(span);
    }
    app.tab_hits = hits;
    f.render_widget(
        Paragraph::new(Line::from(spans)).style(Style::new().bg(BAR_BG)),
        area,
    );
}

fn draw_status_bar(f: &mut Frame, app: &App, area: Rect) {
    let key = Style::new().fg(ACCENT).bg(BAR_BG).add_modifier(Modifier::BOLD);
    let text = Style::new().fg(Color::Gray).bg(BAR_BG);
    let mut spans = Vec::new();

    if let Some(msg) = app.message() {
        spans.push(Span::styled(
            format!(" {msg} "),
            Style::new().fg(Color::Black).bg(Color::Yellow),
        ));
    } else if let Some(n) = app.focused().map(|p| p.scrollback()).filter(|n| *n > 0) {
        spans.push(Span::styled(
            format!(" SCROLL ↑{n} "),
            Style::new().fg(Color::Black).bg(Color::Yellow),
        ));
    }
    for (k, label) in [
        ("Ctrl+T", "tab"),
        ("Ctrl+N", "split"),
        ("Alt+←↑↓→", "move"),
        ("Alt+Shift+←↑↓→", "resize"),
        ("Alt+Z", "zoom"),
        ("Alt+W", "close"),
        ("Ctrl+Shift+C/V", "copy/paste"),
        ("Ctrl+Q", "quit"),
    ] {
        spans.push(Span::styled(format!(" {k}"), key));
        spans.push(Span::styled(format!(" {label} "), text));
    }
    f.render_widget(
        Paragraph::new(Line::from(spans)).style(Style::new().bg(BAR_BG)),
        area,
    );
}

fn color(c: vt100::Color) -> Color {
    match c {
        vt100::Color::Default => Color::Reset,
        vt100::Color::Idx(i) => Color::Indexed(i),
        vt100::Color::Rgb(r, g, b) => Color::Rgb(r, g, b),
    }
}

fn render_pane(buf: &mut Buffer, area: Rect, pane: &Pane) {
    let screen = pane.parser.screen();
    for row in 0..area.height {
        for col in 0..area.width {
            let Some(cell) = screen.cell(row, col) else {
                continue;
            };
            if cell.is_wide_continuation() {
                continue;
            }
            let mut style = Style::new().fg(color(cell.fgcolor())).bg(color(cell.bgcolor()));
            if cell.bold() {
                style = style.add_modifier(Modifier::BOLD);
            }
            if cell.italic() {
                style = style.add_modifier(Modifier::ITALIC);
            }
            if cell.underline() {
                style = style.add_modifier(Modifier::UNDERLINED);
            }
            let selected = pane.selection.is_some_and(|s| !s.is_empty() && s.contains(row, col));
            if cell.inverse() != selected {
                style = style.add_modifier(Modifier::REVERSED);
            }
            let target = &mut buf[(area.x + col, area.y + row)];
            let contents = cell.contents();
            target.set_symbol(if contents.is_empty() { " " } else { &contents });
            target.set_style(style);
        }
    }
}
