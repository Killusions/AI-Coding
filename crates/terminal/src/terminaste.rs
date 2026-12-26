#![forbid(unsafe_code)]

use crate::compress::StepOutcome;
use crate::{GhosttyKey as Key, Grapheme, Rgb, TerminalTheme, types::*};
use rune_core::time::Instant;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
use terminaste_core::{self as vt, TerminalModel, TerminalPoint as Point};

#[path = "blocks.rs"]
mod blocks;
#[path = "shell_bridge.rs"]
mod bridge;
#[path = "mouse_mode.rs"]
mod mouse_mode;

pub struct VtCore {
    model: TerminalModel,
    theme: TerminalTheme,
    cell: (u32, u32),
    size: (u16, u16),
    offset: usize,
    events: Vec<VtEvent>,
    written: u64,
    bells: u64,
    search: Option<(String, usize)>,
    last_mouse: Option<(usize, usize)>,
    mouse: mouse_mode::Tracking,
    shell: bridge::Shell,
}

fn color(vt::Rgb(r, g, b): vt::Rgb) -> Rgb {
    Rgb::new(r, g, b)
}
fn native(c: Rgb) -> vt::Rgb {
    vt::Rgb(c.r, c.g, c.b)
}

impl VtCore {
    pub fn new(
        cols: u16,
        rows: u16,
        scrollback: usize,
        theme: TerminalTheme,
    ) -> Result<Self, String> {
        let size = (cols.max(1), rows.max(1));
        let mut model = TerminalModel::new(size.0.into(), size.1.into(), scrollback);
        model.set_default_colors(native(theme.fg), native(theme.bg));
        Ok(Self {
            model,
            theme,
            cell: (1, 1),
            size,
            offset: 0,
            events: vec![],
            written: 0,
            bells: 0,
            search: None,
            last_mouse: None,
            mouse: mouse_mode::Tracking::default(),
            shell: bridge::Shell::default(),
        })
    }
    pub fn set_theme(&mut self, theme: TerminalTheme) {
        self.model
            .set_default_colors(native(theme.fg), native(theme.bg));
        self.theme = theme;
    }
    pub fn feed(&mut self, bytes: &[u8]) {
        self.mouse.feed(bytes);
        let before = self.model.visible_row_start();
        self.written = self.written.wrapping_add(bytes.len() as u64);
        for chunk in bytes.split_inclusive(|&byte| byte == b'\\') {
            let events = self.model.process_bytes(chunk);
            if !chunk.is_empty()
                && self.model.modes().cursor_visible
                && !events
                    .iter()
                    .any(|e| matches!(e, vt::TerminalEvent::Integration(_)))
            {
                self.shell.painted();
            }
            for event in events {
                match event {
                    vt::TerminalEvent::TitleChanged(title) => {
                        self.events.push(VtEvent::TitleChanged(title))
                    }
                    vt::TerminalEvent::Bell => {
                        self.bells += 1;
                        self.events.push(VtEvent::Bell);
                    }
                    vt::TerminalEvent::Integration(frame) => {
                        self.shell.receive(frame, &mut self.model, &mut self.events, self.size.0.into());
                    }
                    _ => {}
                }
            }
        }
        if self.offset != 0 && !self.uses_blocks() {
            self.offset = (self.offset
                + self.model.visible_row_start().saturating_sub(before) as usize)
                .min(self.model.scrollback_len());
        }
    }
    pub fn resize(&mut self, cols: u16, rows: u16, cw: u32, ch: u32) {
        self.cell = (cw.max(1), ch.max(1));
        self.size = (cols.max(1), rows.max(1));
        self.model.resize(self.size.0.into(), self.size.1.into());
        if !self.uses_blocks() {
            self.offset = self.offset.min(self.model.scrollback_len());
        }
    }
    pub fn take_pty_writes(&mut self) -> Vec<u8> {
        self.model.take_responses()
    }
    pub fn take_events(&mut self) -> Vec<VtEvent> {
        std::mem::take(&mut self.events)
    }
    pub fn render_held(&self) -> bool {
        let modes = self.model.modes();
        !self.interactive_surface()
            && (self.shell.held() || self.shell.editing() && !modes.cursor_visible)
    }
    pub(crate) fn render_hold_deadline(&self) -> Option<Instant> {
        self.shell.hold_deadline()
    }
    pub fn clear_render_hold(&mut self) {
        self.shell.release();
    }
    pub(crate) fn submit_command(&mut self) {
        self.shell.submit();
    }
    pub(crate) fn reset_mouse(&mut self) {
        self.last_mouse = None;
    }
    pub(crate) fn compression_activity(&self) -> u64 {
        self.written
    }
    pub(crate) fn compress_incremental(&mut self) -> StepOutcome {
        StepOutcome::Unsupported
    }
    pub(crate) fn has_cached_rows(&self) -> bool {
        false
    }
    pub(crate) fn trim_row_cache(&mut self) {}
    pub(crate) fn sync_cache_bytes(&mut self, _: &crate::pty::SharedState) {}
    pub(crate) fn clear_screen(&mut self) {
        if !self.model.modes().alternate_screen {
            self.shell.history = blocks::History::default();
            self.shell.clear_selection();
            self.shell.release();
            self.model.clear_selection();
            self.offset = 0;
            if self.shell.editing() {
                return;
            }
            self.feed(b"\x1b[3J\x1b[2J\x1b[H");
            self.offset = 0;
        }
    }
    fn in_editor(&self) -> bool {
        self.shell.editing()
            && !self.model.modes().alternate_screen
            && !self.model.modes().mouse_reporting
    }
    fn display(&self) -> &TerminalModel {
        if self.uses_blocks()
            && let Some(history) = self.shell.history.screen()
        {
            return history;
        }
        &self.model
    }
    fn display_mut(&mut self) -> &mut TerminalModel {
        if self.uses_blocks()
            && let Some(history) = self.shell.history.screen_mut()
        {
            return history;
        }
        &mut self.model
    }
    fn scrollback(&self) -> usize {
        if self.uses_blocks() {
            self.shell.history.scrollback()
        } else {
            self.model.scrollback_len()
        }
    }
    pub fn scroll(&mut self, op: ScrollOp) {
        let max = self.scrollback();
        if self.uses_blocks() {
            match op {
                ScrollOp::Prompt(n) => {
                    self.offset = self.shell.history.navigate(n);
                    return;
                }
                ScrollOp::Bottom => self.shell.history.focus_input(),
                _ => {}
            }
        }
        self.offset = match op {
            ScrollOp::Top => max,
            ScrollOp::Bottom => 0,
            ScrollOp::Row(y) => max.saturating_sub(y),
            ScrollOp::Delta(n) => self
                .offset
                .saturating_add_signed(n.saturating_neg())
                .min(max),
            ScrollOp::Prompt(n) => self
                .offset
                .saturating_add_signed(n.saturating_mul(-(self.size.1 as isize)))
                .min(max),
        };
    }
    fn top(&self) -> u64 {
        self.display()
            .visible_row_start()
            .saturating_sub(self.offset as u64)
    }
    fn point(&self, p: GridPoint) -> Point {
        let (col, row) = match p {
            GridPoint::Viewport { col, row } => (col, self.top() + u64::from(row)),
            GridPoint::Screen { col, row } => {
                (col, self.display().visible_row_start() - self.scrollback() as u64 + u64::from(row))
            }
            GridPoint::Active { col, row } => {
                (col, self.display().visible_row_start() + u64::from(row))
            }
        };
        Point {
            col: col.into(),
            row,
        }
    }
    pub fn select(&mut self, op: SelectionOp) {
        self.shell.clear_selection();
        let cols = usize::from(self.size.0);
        let rows = if self.uses_blocks() {
            self.shell.history.rows()
        } else {
            None
        };
        let last = self.display().visible_row_start()
            + rows.unwrap_or(usize::from(self.size.1)) as u64
            - 1;
        let (mut a, mut b) = match op {
            SelectionOp::Editor { .. }
            | SelectionOp::Suggestion(_)
            | SelectionOp::SuggestionScroll(_) => return,
            SelectionOp::Clear => return self.display_mut().clear_selection(),
            SelectionOp::All => (
                Point {
                    row: self.display().visible_row_start().saturating_sub(self.scrollback() as u64),
                    col: 0,
                },
                Point {
                    row: last,
                    col: cols,
                },
            ),
            SelectionOp::Range { start, end, .. } => {
                let (mut a, mut b) = (self.point(start), self.point(end));
                if (a.row, a.col) > (b.row, b.col) {
                    a.col += 1;
                } else {
                    b.col += 1;
                }
                (a, b)
            }
            SelectionOp::Line(p) => {
                let row = self.point(p).row;
                (Point { row, col: 0 }, Point { row, col: cols })
            }
            SelectionOp::Word(p) => {
                let mut start = self.point(p);
                let mut end = start;
                let Some(row) = self
                    .display()
                    .visible_row(start.row)
                    .or_else(|| self.display().scrollback_row(start.row))
                else {
                    return;
                };
                let word = |col| {
                    row.cells().get(col).is_some_and(|cell: &vt::TerminalCell| {
                        cell.spacer || !cell.text.trim().is_empty()
                    })
                };
                while start.col > 0 && word(start.col - 1) {
                    start.col -= 1;
                }
                while word(end.col) {
                    end.col += 1;
                }
                (start, end)
            }
            SelectionOp::Extend(p) => {
                let Some(s) = self.display().selection() else {
                    return;
                };
                let mut end = self.point(p);
                end.col += 1;
                (s.anchor, end)
            }
            SelectionOp::Nudge { dx, dy } => {
                let Some(s) = self.display().selection() else {
                    return;
                };
                (
                    s.anchor,
                    Point {
                        col: s.focus.col.saturating_add_signed(dx.into()),
                        row: s.focus.row.saturating_add_signed(dy.into()),
                    },
                )
            }
        };
        for p in [&mut a, &mut b] {
            p.row = p.row.clamp(self.display().discarded_rows(), last);
            p.col = p.col.min(cols);
        }
        self.display_mut().set_selection(a, b);
    }
    pub fn selected_text(&self) -> Option<String> {
        if let Some(text) = self.shell.selection() {
            return Some(text.to_owned());
        }
        self.display()
            .selection()
            .map(|_| self.display().selected_text())
    }
    pub(crate) fn editor_selection(&mut self, op: SelectionOp) -> Option<Vec<u8>> {
        if !self.in_editor() {
            return None;
        }
        let data = self.shell.select(op)?;
        self.display_mut().clear_selection();
        Some(data)
    }
    pub fn selected_html(&self) -> Option<String> {
        self.selected_text().map(|s| {
            format!(
                "<pre>{}</pre>",
                s.replace('&', "&amp;")
                    .replace('<', "&lt;")
                    .replace('>', "&gt;")
            )
        })
    }
    pub fn hyperlink_at(&self, col: u16, row: u16) -> Option<String> {
        let point = (self.top() + u64::from(row), usize::from(col));
        self.display()
            .links()
            .into_iter()
            .find(|l| contains(l.range, point))
            .map(|l| l.url)
    }
    pub fn find(&mut self, needle: Option<&str>) {
        self.search = needle.filter(|n| !n.is_empty()).map(|n| (n.to_owned(), 0));
        self.find_step(true);
    }
    pub fn find_step(&mut self, older: bool) {
        let Some((needle, index)) = &self.search else {
            return;
        };
        let hits = self.display().search(needle);
        if hits.is_empty() {
            return;
        }
        let index = (*index + if older { hits.len() - 1 } else { 1 }) % hits.len();
        if let Some(search) = &mut self.search {
            search.1 = index;
        }
        self.offset = (self
            .display()
            .visible_row_start()
            .saturating_sub(hits[index].start.row) as usize)
            .min(self.scrollback());
    }
    pub fn encode_paste(&mut self, text: &str) -> Vec<u8> {
        if self.in_editor() {
            self.scroll(ScrollOp::Bottom);
        }
        if self.in_editor()
            && let Some(bytes) = self.shell.paste(text)
        {
            return bytes;
        }
        vt::encode_paste(text, self.model.modes())
    }
    pub(crate) fn menu_visible(&self) -> bool {
        self.shell.menu_visible()
    }
    pub(crate) fn editing(&self) -> bool {
        self.in_editor()
    }
    pub fn encode_key(&mut self, k: &KeyInput) -> Vec<u8> {
        use vt::KeyCode as Code;
        if matches!(k.action, KeyAction::Release) {
            return vec![];
        }
        if self.in_editor() {
            self.shell.history.focus_input();
            self.display_mut().clear_selection();
            // Let the live shell insert the break even if the last input report is still in flight.
            if k.shift && k.key == Key::Enter && self.model.modes().bracketed_paste {
                return self.encode_paste("\n");
            }
        }
        if self.in_editor()
            && let Some(data) = self.shell.key(k)
        {
            self.offset = 0;
            return data;
        }
        if k.cmd {
            return vec![];
        }
        let code = match k.key {
            Key::Enter => Code::Enter,
            Key::Tab => Code::Tab,
            Key::Backspace => Code::Backspace,
            Key::Escape => Code::Escape,
            Key::ArrowUp => Code::Up,
            Key::ArrowDown => Code::Down,
            Key::ArrowLeft => Code::Left,
            Key::ArrowRight => Code::Right,
            Key::Delete => Code::Delete,
            Key::Home => Code::Home,
            Key::End => Code::End,
            Key::Insert => Code::Insert,
            Key::PageUp => Code::PageUp,
            Key::PageDown => Code::PageDown,
            key if (Key::F1 as u8..=Key::F12 as u8).contains(&(key as u8)) => {
                Code::Function(key as u8 - Key::F1 as u8 + 1)
            }
            _ => {
                if let Some(text) = &k.text
                    && !k.ctrl
                    && !k.alt
                    && !text.is_empty()
                {
                    self.offset = 0;
                    return text.as_bytes().to_vec();
                }
                let Some(c) = k
                    .unshifted_codepoint
                    .and_then(char::from_u32)
                    .or_else(|| k.text.as_ref()?.chars().next())
                else {
                    return vec![];
                };
                Code::Char(c)
            }
        };
        let bytes = vt::encode_key(
            vt::KeyInput {
                code,
                modifiers: vt::Modifiers {
                    shift: k.shift,
                    alt: k.alt,
                    control: k.ctrl,
                    command: k.cmd,
                },
            },
            self.model.modes(),
        );
        if !bytes.is_empty() {
            self.offset = 0;
        }
        bytes
    }
    pub fn encode_mouse(&mut self, m: MouseInput) -> Vec<u8> {
        if !self.model.modes().mouse_reporting {
            return vec![];
        }
        let pos = (
            (m.x_px as u32 / self.cell.0) as usize,
            (m.y_px as u32 / self.cell.1) as usize,
        );
        let motion = matches!(m.kind, MouseKind::Move);
        if motion && (!self.mouse.motion(m.button) || self.last_mouse == Some(pos)) {
            return vec![];
        }
        self.last_mouse = Some(pos);
        let button = match m.button {
            MouseBtn::Left => 0,
            MouseBtn::Middle => 1,
            MouseBtn::Right => 2,
            MouseBtn::None => 3,
            MouseBtn::WheelUp => 64,
            MouseBtn::WheelDown => 65,
            MouseBtn::WheelLeft => 66,
            MouseBtn::WheelRight => 67,
        };
        let code = button
            + 4 * u8::from(m.shift)
            + 8 * u8::from(m.alt)
            + 16 * u8::from(m.ctrl)
            + 32 * u8::from(motion);
        let release = matches!(m.kind, MouseKind::Release);
        if self.model.modes().sgr_mouse {
            return vt::encode_mouse_sgr(code, pos.0, pos.1, !release);
        }
        if pos.0 > 222 || pos.1 > 222 {
            return Vec::new();
        }
        let code = if release { (code & !3) | 3 } else { code };
        vec![27, b'[', b'M', code + 32, pos.0 as u8 + 33, pos.1 as u8 + 33]
    }
    pub fn serialize_vt_capped(&self, max: usize) -> Vec<u8> {
        let start = self
            .model
            .visible_row_start()
            .saturating_sub(max as u64)
            .max(self.model.discarded_rows());
        let mut buf = String::new();
        for i in start..self.model.visible_row_start() {
            if let Some(line) = self.model.row_text(i) {
                buf.push_str(line.trim_end());
                buf.push_str("\r\n");
            }
        }
        let view = self.model.screen_snapshot();
        for (index, cells) in view.cells.iter().enumerate() {
            let start = buf.len();
            for cell in cells {
                if cell.width == vt::TerminalCellWidth::Spacer {
                    continue;
                }
                if cell.secret || cell.style.hidden || cell.text.is_empty() {
                    buf.push(' ');
                    if cell.width == vt::TerminalCellWidth::Wide {
                        buf.push(' ');
                    }
                } else {
                    buf.push_str(&cell.text);
                }
            }
            // Let the emulator wrap on the next printable cell, even after a trailing space.
            if !view.row_wrapped[index] {
                buf.truncate(start + buf[start..].trim_end_matches(' ').len());
                if index + 1 < view.cells.len() {
                    buf.push_str("\r\n");
                }
            }
        }
        buf.push_str(&format!(
            "\x1b[{};{}H",
            view.cursor_row + 1,
            view.cursor_col + 1
        ));
        buf.into_bytes()
    }
    pub(crate) fn uses_blocks(&self) -> bool {
        !self.interactive_surface() && (self.shell.editing() || self.model.has_running_command())
    }

    fn interactive_surface(&self) -> bool {
        let modes = self.model.modes();
        modes.alternate_screen || modes.mouse_reporting
            || (modes.application_cursor && self.model.running_command_uses_terminal_surface())
    }
    pub fn snapshot(&mut self) -> Arc<TerminalSnapshot> {
        let mut view = if self.offset == 0 || self.uses_blocks() {
            self.model.screen_snapshot()
        } else {
            self.model.snapshot_scrolled(self.offset)
        };
        let mut out = TerminalSnapshot::blank(self.size.0, self.size.1, &self.theme);
        out.written = self.written;
        out.bell_count = self.bells;
        out.title = std::mem::take(&mut view.title);
        out.alt_screen = view.modes.alternate_screen;
        if !out.alt_screen && !view.modes.mouse_reporting {
            if self.uses_blocks() && self.model.has_running_command() {
                let mut running = self.model.command_block(0);
                if self.model.running_command_uses_terminal_surface()
                    && let Some(block) = &mut running
                {
                    block.output = self.model.running_command_output();
                }
                self.shell.history.compose(
                    &mut view,
                    &mut out,
                    0,
                    &mut self.offset,
                    running,
                );
            } else {
                self.shell.project(&mut out, &mut view, &mut self.offset);
            }
        }
        out.bracketed_paste = view.modes.bracketed_paste;
        out.mouse_tracking = view.modes.mouse_reporting;
        out.mouse_motion = out.mouse_tracking && self.mouse.motion(MouseBtn::None);
        out.focus_reporting = view.modes.focus_reporting;
        out.cursor.col = view.cursor_col.min(view.cols - 1) as u16;
        out.cursor.row = view.cursor_row.min(view.rows - 1) as u16;
        out.cursor.in_viewport = self.offset == 0 || self.in_editor();
        out.cursor.visible = view.cursor_visible;
        out.cursor.shape = match view.cursor_style {
            vt::CursorStyle::Block => CursorShape::Block,
            vt::CursorStyle::Bar => CursorShape::Bar,
            vt::CursorStyle::Underline => CursorShape::Underline,
        };
        let history = self.scrollback() as u64;
        let len = u64::from(out.input_row.unwrap_or(out.rows));
        out.scrollbar = ScrollbarSnapshot {
            total: history + len,
            len,
            offset: history.saturating_sub(self.offset as u64),
            at_bottom: self.offset == 0,
        };
        out.screen_rows = view
            .cells
            .iter()
            .enumerate()
            .map(|(i, row)| {
                let id = view.visible_row_start + i as u64;
                Arc::new(render_row(
                    row,
                    id,
                    view.row_wrapped[i],
                    &view.link_ranges,
                    view.selection.map(|s| s.range()),
                    &self.theme,
                    !view.modes.alternate_screen,
                ))
            })
            .collect();
        if let Some((needle, index)) = &self.search {
            let hits = self.display().search(needle);
            let visible = hits
                .iter()
                .enumerate()
                .filter_map(|(i, r)| {
                    let row = r.start.row.checked_sub(view.visible_row_start)?;
                    (row < view.rows as u64).then_some(FindHit {
                        row: row as u16,
                        start: r.start.col as u16,
                        end: r.end.col as u16,
                        selected: i == *index,
                    })
                })
                .collect();
            out.find = Some(FindView {
                total: hits.len(),
                selected: Some(*index).filter(|i| *i < hits.len()),
                hits: visible,
            });
        }
        Arc::new(out)
    }
}

fn contains(r: vt::TerminalRange, p: (u64, usize)) -> bool {
    (r.start.row, r.start.col) <= p && p < (r.end.row, r.end.col)
}

// Terminaste's command-block contrast rules, using Rune's linear RGB lookup.
fn block_colors(fg: &mut Rgb, bg: &mut Option<Rgb>, theme: &TerminalTheme) {
    let sum = |c: Rgb| u16::from(c.r) + u16::from(c.g) + u16::from(c.b);
    let white = fg.r > 230 && fg.g > 230 && fg.b > 230;
    if bg.is_some_and(|c| {
        if theme.dark {
            sum(c) > 650 && sum(*fg) >= 420
        } else {
            (c.r < 32 && c.g < 32 && c.b < 32) || (sum(c) < 420 && !white)
        }
    }) {
        *bg = None;
    }
    let rgb = fg.to_rune();
    let luminance = 0.2126 * rgb.r + 0.7152 * rgb.g + 0.0722 * rgb.b;
    if !theme.dark && (white || luminance > 0.88) {
        *fg = theme.fg;
    } else if theme.dark && luminance < 0.12 {
        *fg = theme.ansi_base[8];
    }
}

fn render_row(
    row: &[vt::TerminalCellSnapshot],
    id: u64,
    wrapped: bool,
    links: &[vt::TerminalLink],
    selection: Option<vt::TerminalRange>,
    theme: &TerminalTheme,
    command_block: bool,
) -> TerminalRow {
    let mut text = String::with_capacity(row.len());
    let mut cells = Vec::with_capacity(row.len());
    let mut spans: Vec<BgSpan> = vec![];
    let mut hash = DefaultHasher::new();
    wrapped.hash(&mut hash);
    let mut has_hyperlinks = false;
    let mut links = links
        .iter()
        .filter(|l| l.range.start.row <= id && l.range.end.row >= id);
    let mut link = links.next();
    for (i, c) in row.iter().enumerate() {
        let s = &c.style;
        let selected = selection.is_some_and(|r| contains(r, (id, i)));
        let mut fg = s.foreground.map(color).unwrap_or(theme.fg);
        let mut bg = s.background.map(color);
        if s.inverse {
            let old = fg;
            fg = bg.unwrap_or(theme.bg);
            bg = Some(old);
        } else if command_block && (s.foreground.is_some() || bg.is_some()) {
            block_colors(&mut fg, &mut bg, theme);
        }
        let mut flags = CellFlags(0);
        while link.is_some_and(|l| (l.range.end.row, l.range.end.col) <= (id, i)) {
            link = links.next();
        }
        if link.is_some_and(|l| contains(l.range, (id, i))) {
            flags.0 |= CellFlags::HYPERLINK.0;
            has_hyperlinks = true;
        }
        for (on, flag) in [
            (s.bold, CellFlags::BOLD),
            (s.italic, CellFlags::ITALIC),
            (s.strikethrough, CellFlags::STRIKETHROUGH),
            (s.dim, CellFlags::FAINT),
            (s.hidden, CellFlags::INVISIBLE),
        ] {
            if on {
                flags.0 |= flag.0;
            }
        }
        let width = match c.width {
            vt::TerminalCellWidth::Wide => {
                flags.0 |= CellFlags::WIDE.0;
                2
            }
            vt::TerminalCellWidth::Spacer => {
                flags.0 |= CellFlags::WIDE_SPACER_TAIL.0;
                0
            }
            _ => 1,
        };
        let glyph = if width == 0 {
            ""
        } else if c.secret || s.hidden || c.text.is_empty() {
            " "
        } else {
            &c.text
        };
        let grapheme = Grapheme::from_row_slice(glyph, text.len(), glyph.len());
        text.push_str(glyph);
        (fg, bg, flags.0, selected, s.underline).hash(&mut hash);
        cells.push(RenderedCell {
            grapheme,
            fg,
            flags,
            width,
            selected,
            underline_color: None,
            underline: if s.underline {
                UnderlineKind::Single
            } else {
                UnderlineKind::None
            },
        });
        if let Some(last) = spans.last_mut()
            && last.color == bg
            && last.selected == selected
        {
            last.end_col += 1;
        } else {
            spans.push(BgSpan {
                start_col: i as u16,
                end_col: i as u16 + 1,
                color: bg,
                selected,
            });
        }
    }
    text.hash(&mut hash);
    TerminalRow {
        id: u128::from(id) + 1,
        content_hash: hash.finish(),
        wrapped,
        ascii_1to1: text.is_ascii() && text.len() == row.len(),
        has_hyperlinks,
        cells: cells.into(),
        bg_spans: spans.into(),
        text: text.into(),
    }
}
