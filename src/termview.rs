//! A terminal tab: the PTY session plus its viewport (scrollback, selection)
//! drawn with a CPUI canvas.

use std::path::PathBuf;

use cpui::{Font, Key, Rect, Shortcut, Sizing, Ui, Waker, t};

use crate::keys;
use crate::palette::Palette;
use crate::session::Session;

/// Inner padding of the terminal surface, in logical pixels.
const PAD_X: f32 = 12.0;
const PAD_Y: f32 = 10.0;
const ORIGIN_X: f32 = PAD_X;
const ORIGIN_Y: f32 = PAD_Y;

#[derive(Clone, Copy, PartialEq, Eq, Debug, PartialOrd, Ord)]
pub struct CellPos {
    pub row: u16,
    pub col: u16,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Selection {
    pub start: CellPos,
    pub end: CellPos,
}

impl Selection {
    fn ordered(self) -> (CellPos, CellPos) {
        if (self.start.row, self.start.col) <= (self.end.row, self.end.col) {
            (self.start, self.end)
        } else {
            (self.end, self.start)
        }
    }
}

#[derive(Default, Debug)]
pub struct TermOutcome {
    pub restart: bool,
    pub close: bool,
    pub clicked: bool,
}

pub struct TermTab {
    pub id: u64,
    pub title: String,
    pub cwd: PathBuf,
    pub command: Option<String>,
    pub session: Option<Session>,
    pub spawn_error: Option<String>,
    /// `None` while it runs; `Some(code)` once it exited.
    pub exit: Option<Option<i32>>,
    pub scroll: usize,
    pub selection: Option<Selection>,
    pub selection_text: String,
    anchor: Option<CellPos>,
    pub focus_requested: bool,
    pub font_size: f32,
    focused_last: bool,
    /// SSH destination for remote tabs; `None` for local ones.
    pub ssh: Option<String>,
}

impl TermTab {
    pub fn new(
        id: u64,
        title: impl Into<String>,
        cwd: PathBuf,
        command: Option<String>,
        ssh: Option<String>,
        waker: Waker,
    ) -> TermTab {
        let mut tab = TermTab {
            id,
            title: title.into(),
            cwd,
            command,
            session: None,
            spawn_error: None,
            exit: None,
            scroll: 0,
            selection: None,
            selection_text: String::new(),
            anchor: None,
            focus_requested: true,
            font_size: 13.0,
            focused_last: false,
            ssh,
        };
        tab.start(waker);
        tab
    }

    fn start(&mut self, waker: Waker) {
        self.session = None;
        self.spawn_error = None;
        self.exit = None;
        let result = match &self.ssh {
            Some(dest) => Session::spawn_ssh(waker, dest, &self.cwd, 24, 80),
            None => Session::spawn(waker, &self.cwd, self.command.as_deref(), 24, 80),
        };
        match result {
            Ok(session) => self.session = Some(session),
            Err(error) => self.spawn_error = Some(error),
        }
    }

    pub fn restart(&mut self, waker: Waker) {
        self.scroll = 0;
        self.selection = None;
        self.selection_text.clear();
        self.anchor = None;
        self.start(waker);
    }

    pub fn poll(&mut self) {
        if self.exit.is_none()
            && let Some(code) = self.session.as_mut().and_then(Session::poll_exit)
        {
            self.exit = Some(code);
        }
    }

    pub fn running(&self) -> bool {
        self.session.as_ref().is_some_and(Session::running)
    }

    pub fn screen_size(&self) -> Option<(u16, u16)> {
        self.session.as_ref().and_then(Session::screen_size)
    }

    pub fn write(&mut self, bytes: &[u8]) {
        if let Some(session) = &mut self.session {
            session.write(bytes);
        }
    }

    pub fn show(&mut self, ui: &mut Ui<'_>) -> TermOutcome {
        let mut outcome = TermOutcome::default();
        let theme = ui.theme();
        let palette = Palette::for_theme(&theme);
        let font = Font::mono(self.font_size);
        let metrics = ui.font_system().metrics(font);
        let cell_w = metrics.cell.max(1.0);
        let line_h = (metrics.ascent + metrics.descent).ceil().max(1.0);

        if let Some(session) = &self.session {
            self.scroll = session.set_scrollback(self.scroll);
        }
        let scroll = self.scroll;
        let selection = self.selection;
        let focused_last = self.focused_last;
        let mut cursor_at: Option<(u16, u16)> = None;

        let response = ui
            .canvas(Sizing::FILL, Sizing::FILL)
            .ime()
            .keys(&[Key::Tab, Key::Escape, Key::PageUp, Key::PageDown])
            .aria_label(t!("terminal-aria"))
            .paint(|p| {
                let (w, h) = p.size();
                p.rect(Rect::new(0.0, 0.0, w, h), palette.bg);
                p.opaque();
                let (rows, cols) = grid_dims(w, h, cell_w, line_h);
                let Some(session) = &self.session else {
                    let message = match &self.spawn_error {
                        Some(error) => error.clone(),
                        None => t!("terminal-not-started").to_string(),
                    };
                    p.text(Font::ui(13.0), (ORIGIN_X, ORIGIN_Y), message, palette.fg);
                    return;
                };
                session.with_parser(|parser| {
                    let screen = parser.screen();
                    cursor_at = Some(screen.cursor_position());
                    let grid = Grid {
                        font,
                        cell_w,
                        line_h,
                        origin: (ORIGIN_X, ORIGIN_Y),
                    };
                    if let Some(sel) = selection {
                        draw_selection(p, sel, &palette, grid, cols);
                    }
                    draw_rows(p, screen, &palette, grid, cols, rows);
                    if scroll == 0 {
                        draw_cursor(p, screen, &palette, grid, focused_last);
                    }
                    if scroll > 0 {
                        let label = t!("terminal-scrolled", lines = scroll).to_string();
                        let label_font = Font::ui(11.0);
                        let width = p.measure(label_font, &label);
                        p.text(
                            label_font,
                            (w - width - ORIGIN_X, ORIGIN_Y),
                            &label,
                            palette.fg,
                        );
                    }
                });
            });

        let rect = response.rect();
        let (rows, cols) = grid_dims(rect.w, rect.h, cell_w, line_h);
        if let Some((rows, cols)) = resize_dims(rect.w, rect.h, cell_w, line_h)
            && let Some(session) = &mut self.session
        {
            session.resize(rows, cols);
        }

        if self.focus_requested {
            ui.focus(&response);
            self.focus_requested = false;
        }
        self.focused_last = response.focused();

        if response.focused() {
            // CPUI handles Tab as focus traversal. For a terminal, Tab belongs
            // to the shell (completion): take it before after_layout moves the
            // keyboard focus to the next button.
            let tab = ui.take_key(Key::Tab);
            let text = ui
                .ime_on(&response)
                .map(|ime| ime.text().to_string())
                .unwrap_or_default();
            let mut shortcuts = ui.input().shortcuts.clone();
            if tab {
                shortcuts.push(Shortcut {
                    mods: cpui::Mods {
                        shift: ui.input().shift,
                        ..cpui::Mods::default()
                    },
                    key: cpui::KeyCode::Named(Key::Tab),
                });
            }
            let encoded = keys::encode(&shortcuts, &text, !self.selection_text.is_empty());
            if encoded.copy {
                let copy = self.selection_text.clone();
                if !copy.is_empty() {
                    ui.copy_text(&copy);
                    // Consume the selection like a console does, so the next
                    // Ctrl+C is an interrupt again.
                    self.selection = None;
                    self.selection_text.clear();
                }
            }
            let mut wrote = !encoded.bytes.is_empty();
            if encoded.paste
                && let Some(text) = crate::shell_env::clipboard_paste_text(ui)
            {
                self.write(text.as_bytes());
                wrote = true;
            }
            if response.hovered()
                && let Some(text) = crate::shell_env::format_paste_paths(ui.dropped_files())
            {
                self.write(text.as_bytes());
                wrote = true;
            }
            self.write(&encoded.bytes);
            if wrote {
                self.scroll = 0;
                self.selection = None;
                self.selection_text.clear();
                if let Some(session) = &self.session {
                    session.set_scrollback(0);
                }
            }
            if let (Some((row, col)), 0) = (cursor_at, scroll) {
                ui.set_ime_caret(
                    &response,
                    Rect::new(
                        ORIGIN_X + f32::from(col) * cell_w,
                        ORIGIN_Y + f32::from(row) * line_h,
                        cell_w,
                        line_h,
                    ),
                );
            }
        }

        let (pointer, pressed, down) = {
            let input = ui.input();
            (input.pointer, input.pressed, input.down)
        };
        if response.hovered()
            && pressed
            && let Some(cell) = cell_at(rect, pointer, cell_w, line_h, cols, rows)
        {
            outcome.clicked = true;
            self.anchor = Some(cell);
            self.selection = Some(Selection {
                start: cell,
                end: cell,
            });
        }
        if let Some(anchor) = self.anchor
            && down
            && let Some(cell) = cell_at_clamped(rect, pointer, cell_w, line_h, cols, rows)
        {
            self.selection = Some(Selection {
                start: anchor,
                end: cell,
            });
        }
        if self.anchor.is_some() && !down {
            self.anchor = None;
            if let Some(sel) = self.selection
                && sel.start == sel.end
            {
                // A plain click (no drag) on a link opens it in the browser.
                if let Some(session) = &self.session
                    && let Some(url) = session
                        .with_parser(|parser| url_at(parser.screen(), sel.start, cols))
                        .flatten()
                {
                    crate::shell_env::open_url(&url);
                }
                self.selection = None;
            }
        }
        self.selection_text = match (self.selection, &self.session) {
            (Some(sel), Some(session)) => session
                .with_parser(|parser| selection_text(parser.screen(), sel, cols))
                .unwrap_or_default(),
            _ => String::new(),
        };

        let wheel = ui.input().scroll;
        if response.hovered() && wheel != 0.0 {
            let lines = (wheel / line_h).round() as i64;
            if lines != 0 {
                let target = (self.scroll as i64 - lines).max(0) as usize;
                self.scroll = self
                    .session
                    .as_ref()
                    .map(|s| s.set_scrollback(target))
                    .unwrap_or(0);
                self.selection = None;
                self.selection_text.clear();
            }
        }

        let target = response;
        let mut restart = false;
        let mut close = false;
        ui.context_menu(&target).children(|ui| {
            let has_selection = !self.selection_text.is_empty();
            if ui
                .menu_item(t!("menu-copy"))
                .disabled(!has_selection)
                .clicked()
            {
                let text = self.selection_text.clone();
                ui.copy_text(&text);
            }
            if ui.menu_item(t!("menu-paste")).clicked()
                && let Some(text) = crate::shell_env::clipboard_paste_text(ui)
            {
                self.write(text.as_bytes());
            }
            if ui.menu_item(t!("menu-select-all")).clicked() {
                self.selection = Some(Selection {
                    start: CellPos { row: 0, col: 0 },
                    end: CellPos {
                        row: rows.saturating_sub(1),
                        col: cols.saturating_sub(1),
                    },
                });
            }
            if ui.menu_item(t!("menu-clear")).clicked() {
                self.write(b"\x0c");
                self.scroll = 0;
                if let Some(session) = &self.session {
                    session.set_scrollback(0);
                }
            }
            ui.menu_separator();
            if ui.menu_item(t!("menu-restart-tab")).clicked() {
                restart = true;
            }
            if ui.menu_item(t!("menu-close-tab")).clicked() {
                close = true;
            }
        });
        outcome.restart = restart;
        outcome.close = close;
        outcome
    }
}

/// The character grid that fits in `w`×`h`, at least one cell each way.
fn grid_dims(w: f32, h: f32, cell_w: f32, line_h: f32) -> (u16, u16) {
    let cols = ((w - 2.0 * ORIGIN_X) / cell_w)
        .floor()
        .clamp(1.0, f32::from(u16::MAX));
    let rows = ((h - 2.0 * ORIGIN_Y) / line_h)
        .floor()
        .clamp(1.0, f32::from(u16::MAX));
    (rows as u16, cols as u16)
}

/// The size to give the PTY, or `None` while the canvas has no usable size.
///
/// A canvas that has not been laid out yet reports an empty rectangle; resizing
/// the PTY to the one-row grid that yields makes the shell wrap in a grid where
/// vt100 cannot scroll (it underflows), so wait for a real size instead.
fn resize_dims(w: f32, h: f32, cell_w: f32, line_h: f32) -> Option<(u16, u16)> {
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let (rows, cols) = grid_dims(w, h, cell_w, line_h);
    (rows >= 2 && cols >= 2).then_some((rows, cols))
}

fn cell_at(
    rect: Rect,
    pointer: Option<(f32, f32)>,
    cell_w: f32,
    line_h: f32,
    cols: u16,
    rows: u16,
) -> Option<CellPos> {
    let (x, y) = pointer?;
    let cx = ((x - rect.x - ORIGIN_X) / cell_w).floor();
    let cy = ((y - rect.y - ORIGIN_Y) / line_h).floor();
    if cx < 0.0 || cy < 0.0 || cx >= f32::from(cols) || cy >= f32::from(rows) {
        return None;
    }
    Some(CellPos {
        row: cy as u16,
        col: cx as u16,
    })
}

fn cell_at_clamped(
    rect: Rect,
    pointer: Option<(f32, f32)>,
    cell_w: f32,
    line_h: f32,
    cols: u16,
    rows: u16,
) -> Option<CellPos> {
    let (x, y) = pointer?;
    let cx = ((x - rect.x - ORIGIN_X) / cell_w).floor();
    let cy = ((y - rect.y - ORIGIN_Y) / line_h).floor();
    Some(CellPos {
        row: (cy.max(0.0) as u16).min(rows.saturating_sub(1)),
        col: (cx.max(0.0) as u16).min(cols.saturating_sub(1)),
    })
}

/// The link under `cell`, if the click landed on one.
///
/// Terminals get links in two ways: OSC 8 hyperlinks (which the vendored vt100
/// parser does not carry) and plain URLs in the text, which is what `gh auth
/// login` and friends print. This reads the latter straight off the screen,
/// joining soft-wrapped rows so a URL split at the right edge still resolves.
fn url_at(screen: &vt100::Screen, cell: CellPos, cols: u16) -> Option<String> {
    let (rows, _) = screen.size();
    let mut first = cell.row;
    while first > 0 && screen.row_wrapped(first - 1) {
        first -= 1;
    }
    let mut last = cell.row;
    while last + 1 < rows && screen.row_wrapped(last) {
        last += 1;
    }

    // One entry per visible character, tagged with the cell it came from.
    let mut chars: Vec<(char, CellPos)> = Vec::new();
    for row in first..=last {
        for col in 0..cols {
            let Some(content) = screen.cell(row, col) else {
                continue;
            };
            if content.is_wide_continuation() {
                continue;
            }
            let contents = content.contents();
            if contents.is_empty() {
                chars.push((' ', CellPos { row, col }));
            } else {
                for ch in contents.chars() {
                    chars.push((ch, CellPos { row, col }));
                }
            }
        }
    }

    let mut i = 0;
    while i < chars.len() {
        let rest = &chars[i..];
        let prefix = ["https://", "http://"].into_iter().find(|prefix| {
            rest.len() >= prefix.len()
                && rest
                    .iter()
                    .zip(prefix.chars())
                    .all(|((ch, _), want)| *ch == want)
        });
        let Some(prefix) = prefix else {
            i += 1;
            continue;
        };

        let mut end = i + prefix.len();
        while end < chars.len() && !is_url_breaker(chars[end].0) {
            end += 1;
        }
        // Sentence punctuation and a closing bracket usually belong to the
        // output, not to the link.
        while end > i + prefix.len() && !is_url_body(chars[end - 1].0) {
            end -= 1;
        }

        if chars[i..end].iter().any(|(_, pos)| *pos == cell) {
            let url: String = chars[i..end].iter().map(|(ch, _)| *ch).collect();
            return Some(url);
        }
        i = end.max(i + 1);
    }
    None
}

/// Characters that end a URL.
fn is_url_breaker(ch: char) -> bool {
    ch.is_whitespace()
        || ch.is_control()
        || matches!(
            ch,
            '<' | '>' | '"' | '\'' | '`' | '|' | '(' | ')' | '[' | ']' | '{' | '}' | '\\' | '^'
        )
}

/// Characters that stay in a URL when they are its last character.
fn is_url_body(ch: char) -> bool {
    !matches!(ch, '.' | ',' | ';' | ':' | '!' | '?' | '*')
}

fn selection_text(screen: &vt100::Screen, sel: Selection, cols: u16) -> String {
    let (a, b) = sel.ordered();
    let mut out = String::new();
    for row in a.row..=b.row {
        let c0 = if row == a.row { a.col } else { 0 };
        let c1 = if row == b.row {
            b.col.min(cols.saturating_sub(1))
        } else {
            cols.saturating_sub(1)
        };
        let mut line = String::new();
        for col in c0..=c1 {
            if let Some(cell) = screen.cell(row, col)
                && !cell.is_wide_continuation()
            {
                line.push_str(&cell.contents());
            }
        }
        out.push_str(line.trim_end());
        if row != b.row {
            out.push('\n');
        }
    }
    out
}

fn draw_selection(
    p: &mut cpui::Painter<'_>,
    sel: Selection,
    palette: &Palette,
    grid: Grid,
    cols: u16,
) {
    let (a, b) = sel.ordered();
    for row in a.row..=b.row {
        let c0 = if row == a.row { a.col } else { 0 };
        let c1 = if row == b.row {
            b.col.min(cols.saturating_sub(1))
        } else {
            cols.saturating_sub(1)
        };
        p.rect(
            Rect::new(
                grid.origin.0 + f32::from(c0) * grid.cell_w,
                grid.origin.1 + f32::from(row) * grid.line_h,
                f32::from(c1 - c0 + 1) * grid.cell_w,
                grid.line_h,
            ),
            palette.selection,
        );
    }
}

/// The geometry of the character grid: font, cell size and where it starts.
#[derive(Clone, Copy)]
struct Grid {
    font: Font,
    cell_w: f32,
    line_h: f32,
    origin: (f32, f32),
}

fn draw_rows(
    p: &mut cpui::Painter<'_>,
    screen: &vt100::Screen,
    palette: &Palette,
    grid: Grid,
    cols: u16,
    rows: u16,
) {
    let Grid {
        font,
        cell_w,
        line_h,
        origin,
    } = grid;
    let (screen_rows, screen_cols) = screen.size();
    let rows = rows.min(screen_rows);
    let cols = cols.min(screen_cols);
    for row in 0..rows {
        let mut col = 0u16;
        while col < cols {
            let Some(first) = screen.cell(row, col) else {
                col += 1;
                continue;
            };
            if first.is_wide_continuation() {
                col += 1;
                continue;
            }
            let style = cell_style(first, palette);
            let start = col;
            let mut end = col;
            while end < cols {
                let Some(cell) = screen.cell(row, end) else {
                    break;
                };
                if cell.is_wide_continuation() || cell_style(cell, palette) != style {
                    break;
                }
                end = end.saturating_add(if cell.is_wide() { 2 } else { 1 });
            }
            let end = end.min(cols);
            if end <= start {
                col += 1;
                continue;
            }
            let (fg, bg, bold, italic, underline) = style;
            let x = origin.0 + f32::from(start) * cell_w;
            let width = f32::from(end - start) * cell_w;
            let y = origin.1 + f32::from(row) * line_h;
            if bg != palette.bg {
                p.rect(Rect::new(x, y, width, line_h), bg);
            }
            let mut run_font = font;
            if bold {
                run_font = run_font.bold();
            }
            if italic {
                run_font = run_font.italic();
            }
            if underline {
                p.rect(Rect::new(x, y + line_h - 1.0, width, 1.0), fg);
            }
            // Place each cell at its own grid column instead of relying on the
            // font's advances: fallback CJK glyphs are not exactly two cells
            // wide, so drawing a mixed run as one string makes the rest of the
            // line drift and overlap the next style run. Pure ASCII (where the
            // mono font keeps one cell per glyph) is batched for speed.
            for (col, text) in run_pieces(screen, row, start, end) {
                let x = origin.0 + f32::from(col) * cell_w;
                p.text(run_font, (x, y), &text, fg);
            }
            col = end;
        }
    }
}

/// Splits one style run into the pieces to draw, each with the column it starts at.
///
/// ASCII cells are batched into one string, since the mono font keeps one cell
/// per glyph. Wide and non-ASCII cells are their own piece, so a fallback glyph
/// cannot shift the rest of the run. Empty cells — columns the shell skipped
/// with cursor movement instead of writing a space — end a piece: they still
/// take a column, so the cells after them keep their own columns instead of
/// sliding left, away from the cursor.
fn run_pieces(screen: &vt100::Screen, row: u16, start: u16, end: u16) -> Vec<(u16, String)> {
    let mut pieces = Vec::new();
    let mut run_col = start;
    let mut text = String::new();
    let mut c = start;
    while c < end {
        let Some(cell) = screen.cell(row, c) else {
            break;
        };
        if cell.is_wide_continuation() {
            c += 1;
            continue;
        }
        let contents = cell.contents();
        let wide = cell.is_wide();
        if contents.is_empty() {
            if !text.is_empty() {
                pieces.push((run_col, std::mem::take(&mut text)));
            }
        } else if !wide && contents.is_ascii() {
            if text.is_empty() {
                run_col = c;
            }
            text.push_str(&contents);
        } else {
            if !text.is_empty() {
                pieces.push((run_col, std::mem::take(&mut text)));
            }
            pieces.push((c, contents));
        }
        c += if wide { 2 } else { 1 };
    }
    if !text.is_empty() {
        pieces.push((run_col, text));
    }
    pieces
}

fn cell_style(
    cell: &vt100::Cell,
    palette: &Palette,
) -> (cpui::Color, cpui::Color, bool, bool, bool) {
    let mut fg = palette.color(cell.fgcolor(), palette.fg);
    let mut bg = palette.color(cell.bgcolor(), palette.bg);
    if cell.inverse() {
        std::mem::swap(&mut fg, &mut bg);
    }
    (fg, bg, cell.bold(), cell.italic(), cell.underline())
}

fn draw_cursor(
    p: &mut cpui::Painter<'_>,
    screen: &vt100::Screen,
    palette: &Palette,
    grid: Grid,
    focused: bool,
) {
    let Grid {
        font,
        cell_w,
        line_h,
        origin,
    } = grid;
    if screen.hide_cursor() {
        return;
    }
    let (row, col) = screen.cursor_position();
    let (rows, cols) = screen.size();
    if row >= rows || col >= cols {
        return;
    }
    let x = origin.0 + f32::from(col) * cell_w;
    let y = origin.1 + f32::from(row) * line_h;
    let text = screen
        .cell(row, col)
        .map(|cell| cell.contents())
        .unwrap_or_default();
    if focused {
        p.rect(Rect::new(x, y, cell_w, line_h), palette.cursor);
        p.text(font, (x, y), &text, palette.bg);
    } else {
        p.line((x, y), (x + cell_w, y), 1.0, palette.cursor);
        p.line(
            (x, y + line_h),
            (x + cell_w, y + line_h),
            1.0,
            palette.cursor,
        );
        p.line((x, y), (x, y + line_h), 1.0, palette.cursor);
        p.line(
            (x + cell_w, y),
            (x + cell_w, y + line_h),
            1.0,
            palette.cursor,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_collapsed_canvas_never_resizes_the_pty() {
        assert_eq!(resize_dims(0.0, 0.0, 8.0, 16.0), None);
        assert_eq!(
            resize_dims(40.0, 20.0, 8.0, 16.0),
            None,
            "less than one row and column once the padding is taken"
        );
        assert_eq!(resize_dims(400.0, 300.0, 8.0, 16.0), Some((17, 47)));
    }

    fn pieces(bytes: &[u8]) -> Vec<(u16, String)> {
        let mut parser = vt100::Parser::new(4, 20, 0);
        parser.process(bytes);
        run_pieces(parser.screen(), 0, 0, 20)
    }

    #[test]
    fn ascii_cells_share_one_piece() {
        assert_eq!(pieces(b"AGY     AGY"), vec![(0, "AGY     AGY".to_string())]);
    }

    #[test]
    fn skipped_columns_keep_the_cells_after_them_in_place() {
        // Typing a space in the middle of a line makes line editors redraw only
        // the changed part and skip over the untouched columns with cursor
        // movement (CSI C), leaving those cells empty rather than spaces.
        let mut parser = vt100::Parser::new(4, 20, 0);
        parser.process(b"AGY\x1b[5CAGY");
        let screen = parser.screen();
        for col in 3..8 {
            assert!(
                screen.cell(0, col).unwrap().contents().is_empty(),
                "column {col} should be an empty cell"
            );
        }
        assert_eq!(
            run_pieces(screen, 0, 0, 20),
            vec![(0, "AGY".to_string()), (8, "AGY".to_string())],
            "the second word must stay at column 8, not slide to column 3"
        );
        assert_eq!(screen.cursor_position(), (0, 11));
    }

    #[test]
    fn a_wide_or_fallback_cell_is_its_own_piece() {
        // '中' is two cells wide; 'é' is one cell but has no ASCII glyph.
        assert_eq!(
            pieces("a中b é".as_bytes()),
            vec![
                (0, "a".to_string()),
                (1, "中".to_string()),
                (3, "b ".to_string()),
                (5, "é".to_string()),
            ]
        );
    }

    fn url_under(text: &[u8], row: u16, col: u16, size: (u16, u16)) -> Option<String> {
        let mut parser = vt100::Parser::new(size.0, size.1, 0);
        parser.process(text);
        url_at(parser.screen(), CellPos { row, col }, size.1)
    }

    #[test]
    fn a_printed_url_is_found_under_the_pointer() {
        let text = b"! First copy your one-time code: ABCD-1234\r\nPress Enter to open https://github.com/login/device in your browser...";
        let size = (10, 90);
        // "Press Enter to open " is 20 columns, so the link starts at column 20.
        assert_eq!(
            url_under(text, 1, 20, size).as_deref(),
            Some("https://github.com/login/device"),
            "clicking anywhere inside the link resolves it"
        );
        assert_eq!(
            url_under(text, 1, 45, size).as_deref(),
            Some("https://github.com/login/device")
        );
        assert_eq!(url_under(text, 1, 19, size), None, "the gap before it");
        assert_eq!(url_under(text, 1, 60, size), None, "the gap after it");
        assert_eq!(url_under(text, 0, 30, size), None, "the code is not a link");
    }

    #[test]
    fn trailing_punctuation_is_not_part_of_the_link() {
        let text = b"see (https://example.com/a?b=1&c=2), then go.";
        let size = (4, 60);
        assert_eq!(
            url_under(text, 0, 15, size).as_deref(),
            Some("https://example.com/a?b=1&c=2")
        );
    }

    #[test]
    fn a_link_split_by_a_soft_wrap_is_joined() {
        let mut parser = vt100::Parser::new(4, 33, 0);
        parser.process(b"open https://github.com/login/device right away");
        let screen = parser.screen();
        let (_, cols) = screen.size();
        assert!(screen.row_wrapped(0), "row 0 should soft-wrap into row 1");
        assert_eq!(
            url_at(screen, CellPos { row: 1, col: 0 }, cols).as_deref(),
            Some("https://github.com/login/device"),
            "the tail on the next row still resolves the whole link"
        );
        assert_eq!(
            url_at(
                screen,
                CellPos {
                    row: 0,
                    col: cols - 1
                },
                cols
            )
            .as_deref(),
            Some("https://github.com/login/device")
        );
    }
}
