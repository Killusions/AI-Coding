use std::ops::Range;

use opencode_code_view::diff::view::{diff_look, single_number};
use opencode_kernel::Slot;
use rune::{Caret, Color, El, TextEdit, TextHighlight, Tx, text_input};
use rune_kit::diff::{DiffMode, DiffRowMeta, DiffState, Expand, FileDiff, LineRef, Side};
use rune_kit::syntax::SyntaxTheme;
use rune_psychoscript::NodeArgs;
mod comment;

use super::nodes::field::{
    HandedKey, edit_target, find_handed_key, notify_aux_or_changed, notify_aux_or_key,
};
use crate::App;
use crate::palette::{kit, pal};
use crate::plugin_host::cx::{self, Dep};
use crate::plugin_host::native::diff;

const VIEW: &str = "current-file-diff";
const INPUT: &str = "diff-hunk-input";
const LINE_PREFIX: &str = "editable-diff-line-";
static BUFFER: Slot<Buffer> = Slot::new();

pub(in crate::plugin_host) fn revision(app: &App, session: &str) -> u64 {
    app.kernel
        .slots
        .try_untracked(&BUFFER)
        .filter(|b| b.session == session)
        .map_or(0, |b| b.state.rev())
}

#[derive(Default)]
struct Buffer {
    comment: comment::State,
    session: String,
    id: String,
    state: DiffState,
    active: usize,
    combined: bool,
    review_rev: Option<u64>,
    expanded: bool,
    reveal: u64,
    hunk: Option<HunkEditor>,
    search_selection: Option<(Range<usize>, Vec<usize>)>,
    pending: Option<PendingCaret>,
}

struct PendingCaret {
    session: String,
    path: String,
    line: u32,
    start: usize,
    end: (u32, usize),
}

struct HunkEditor {
    first: u32,
    replaced: Range<usize>,
    input: TextEdit,
    lines: Vec<usize>,
    carets: Vec<Caret>,
    crlf: bool,
}

fn line_starts(text: &str) -> Vec<usize> {
    std::iter::once(0)
        .chain(text.match_indices('\n').map(|(at, _)| at + 1))
        .collect()
}

fn line_content(text: &str, starts: &[usize], index: usize) -> Range<usize> {
    let start = starts[index];
    let end = starts.get(index + 1).copied().unwrap_or(text.len());
    let raw = &text[start..end];
    let line = raw
        .strip_suffix("\r\n")
        .or_else(|| raw.strip_suffix('\n'))
        .unwrap_or(raw);
    start..start + line.len()
}

fn hunk_lines(file: &FileDiff, line: u32) -> Option<Range<u32>> {
    let after = file
        .hunks
        .partition_point(|hunk| hunk.first(Side::New) <= line);
    let hunk = file.hunks.get(after.checked_sub(1)?)?;
    let first = hunk.first(Side::New);
    let lines = first..first.saturating_add(hunk.new_count);
    lines.contains(&line).then_some(lines)
}

impl HunkEditor {
    fn new(text: &str, lines: Range<u32>) -> Option<Self> {
        let starts = line_starts(text);
        let start = *starts.get(lines.start as usize - 1)?;
        let last = (lines.end as usize).checked_sub(2)?;
        if last >= starts.len() {
            return None;
        }
        let replaced = start..line_content(text, &starts, last).end;
        let raw = &text[replaced.clone()];
        let endings = if raw.contains('\n') { raw } else { text };
        let crlf = endings.contains("\r\n")
            && endings
                .match_indices('\n')
                .all(|(at, _)| at > 0 && endings.as_bytes()[at - 1] == b'\r');
        let mut input = TextEdit::new(if crlf {
            raw.replace("\r\n", "\n")
        } else {
            raw.to_owned()
        });
        input.set_return_inserts_newline(true);
        input.set_line_home_end(true);
        Some(Self {
            first: lines.start,
            replaced,
            lines: line_starts(&input.text),
            carets: input.carets(),
            input,
            crlf,
        })
    }

    fn line(&self, line: u32) -> Option<Range<usize>> {
        let idx = line.checked_sub(self.first)? as usize;
        (idx < self.lines.len()).then(|| line_content(&self.input.text, &self.lines, idx))
    }

    fn offset(&self, line: u32, shown: usize, wrap: bool) -> Option<usize> {
        let range = self.line(line)?;
        Some(range.start + raw_at(&self.input.text[range], wrap, shown))
    }
}

// Diff text keeps its authored tab but adds padding and wrap opportunities for display.
fn display_offsets(line: &str, wrap: bool) -> impl Iterator<Item = (usize, usize)> + '_ {
    let mut col = 0;
    let mut shown = 0;
    let mut chars = line.char_indices().peekable();
    std::iter::once((0, 0)).chain(std::iter::from_fn(move || {
        let (at, ch) = chars.next()?;
        shown += ch.len_utf8();
        col += 1;
        if ch == '\t' {
            let pad = (4 - col % 4) % 4;
            shown += pad;
            col += pad;
        } else if wrap
            && matches!(ch, '.' | '(' | '[' | '/')
            && chars.peek().is_some_and(|(_, c)| !c.is_whitespace())
        {
            shown += '\u{200b}'.len_utf8();
        }
        Some((at + ch.len_utf8(), shown))
    }))
}

fn shown_at(line: &str, wrap: bool, byte: usize) -> usize {
    display_offsets(line, wrap)
        .take_while(|&(raw, _)| raw <= byte)
        .last()
        .map_or(0, |(_, shown)| shown)
}

fn raw_at(line: &str, wrap: bool, offset: usize) -> usize {
    display_offsets(line, wrap)
        .min_by_key(|&(_, shown)| shown.abs_diff(offset))
        .map_or(0, |(raw, _)| raw)
}

fn append_selection(
    text: &mut El,
    raw: &str,
    wrap: bool,
    line: Range<usize>,
    caret: Caret,
    ink: Color,
    selection: Color,
) {
    let (start, end) = caret.range();
    let from = line.start.max(start);
    let to = line.end.min(end);
    let hl = if from < to {
        TextHighlight::new(
            shown_at(raw, wrap, from - line.start)..shown_at(raw, wrap, to - line.start),
            selection,
        )
        .pad(0.0)
        .radius(0.0)
    } else if start == end && (line.start..=line.end).contains(&caret.focus) {
        TextHighlight::caret(shown_at(raw, wrap, caret.focus - line.start), ink).caret_width(1.5)
    } else if line.is_empty() && start <= line.start && line.start < end {
        TextHighlight::caret(0, selection).caret_width(6.0)
    } else {
        return;
    };
    *text = std::mem::replace(text, rune::el()).text_highlight(hl);
}

impl Buffer {
    fn open_hunk(&mut self, line: u32) -> Option<&mut HunkEditor> {
        if !self.hunk.as_ref().is_some_and(|h| h.line(line).is_some()) {
            let file = &self.state.files()[self.active];
            self.hunk = hunk_lines(file, line)
                .and_then(|lines| HunkEditor::new(file.text(Side::New)?, lines));
        }
        self.hunk.as_mut()
    }

    fn place(&mut self, line: u32, shown: usize, end: (u32, usize), mods: rune::Mods) -> bool {
        let wrap = self.state.wrap();
        let same = self.hunk.as_ref().is_some_and(|h| h.line(line).is_some());
        let Some(hunk) = self.open_hunk(line) else {
            return false;
        };
        let (Some(mut anchor), Some(focus)) = (
            hunk.offset(line, shown, wrap),
            hunk.offset(end.0, end.1, wrap),
        ) else {
            return false;
        };
        if same && mods.shift && anchor == focus {
            anchor = hunk.carets[0].anchor;
        }
        let others = hunk.carets.iter().copied().filter(|_| same && mods.alt);
        hunk.input
            .set_carets(Caret::selection(anchor, focus), others);
        hunk.carets = hunk.input.carets();
        hunk.input.focused = true;
        self.search_selection = None;
        self.state.invalidate_highlights();
        true
    }

    fn update_file(&mut self, text: &str) {
        let files = self.state.files();
        let Some(active) = files.get(self.active) else {
            return;
        };
        let Some(old) = active.text(Side::Old) else {
            return;
        };
        let mut next = files.to_vec();
        next[self.active] = FileDiff::from_texts(active.path(), old, text);
        let folds: Vec<_> = files
            .iter()
            .enumerate()
            .map(|(i, file)| {
                let open: Vec<_> = (0..=file.hunks.len())
                    .filter(|g| self.state.hidden(i, *g) == Some(0))
                    .collect();
                (self.state.collapsed(i), file.hunks.len(), open)
            })
            .collect();
        self.state.set_files(next);
        if self.expanded {
            self.state.set_gaps_expanded(true);
        }
        for (file, (collapsed, count, open)) in folds.into_iter().enumerate() {
            if self.state.files()[file].hunks.len() == count {
                for gap in open {
                    self.state.expand(file, gap, Expand::All);
                }
            }
            if collapsed {
                self.state.set_collapsed(file, true);
            }
        }
    }
}

fn code_text(row: &mut El, split: bool) -> Option<&mut El> {
    row.expand_memo();
    let row = if split {
        row.children
            .iter_mut()
            .find(|el| el.key.as_deref() == Some("new"))?
    } else {
        row
    };
    row.children
        .iter_mut()
        .find(|el| el.key.as_deref() == Some("code"))?
        .children
        .iter_mut()
        .find(|el| el.key.as_deref() == Some("text"))
}

fn edit_range(
    app: &mut App,
    sid: &str,
    file: usize,
    start: (u32, usize),
    end: (u32, usize),
    tx: &mut Tx,
) {
    let b = app.kernel.slots.get_mut(&BUFFER);
    let Some(source) = b.state.files().get(file) else {
        return;
    };
    if !hunk_lines(source, start.0).is_some_and(|lines| lines.contains(&end.0)) {
        tx.blur();
        return;
    }
    if file != b.active {
        let path = source.path().to_owned();
        b.pending = Some(PendingCaret {
            session: sid.to_owned(),
            path: path.clone(),
            line: start.0,
            start: start.1,
            end,
        });
        diff::focus_impl(app, sid, &path, tx);
    } else if b.place(start.0, start.1, end, tx.mods()) {
        crate::plugin_host::bump_scope(crate::plugin_host::SurfaceScope::Panels);
        tx.clear_text_selection();
        tx.focus_when_shown(INPUT, false);
        tx.instant();
    }
}

fn endpoint(text: &rune::SelectedText) -> Option<(usize, u32)> {
    let (file, line) = text.key()?.strip_prefix(LINE_PREFIX)?.split_once('-')?;
    Some((file.parse().ok()?, line.parse().ok()?))
}

// Rune owns dragging, scrolling and copying across virtual rows. Only hand an
// editable range to the hunk input once the pointer has been released.
fn selected(app: &mut App, sid: &str, change: &rune::SelectionChange, tx: &mut Tx) {
    if change.dragging() {
        return tx.live_only();
    }
    if change.cleared() {
        return;
    }
    let Some(sel) = change.selection().filter(|s| !s.truncated()) else {
        return;
    };
    let mut texts = sel.texts().iter().filter(|t| t.is_selected());
    let Some(first) = texts.next() else { return };
    let last = texts.next_back().unwrap_or(first);
    let (Some((file, a)), Some((other, b))) = (endpoint(first), endpoint(last)) else {
        return;
    };
    if file == other {
        let mut start = (a, first.range().start);
        let mut end = (b, last.range().end);
        if sel.backward() {
            std::mem::swap(&mut start, &mut end);
        }
        edit_range(app, sid, file, start, end, tx);
    } else {
        tx.blur();
    }
}

fn decorate(
    app: &App,
    meta: DiffRowMeta,
    mut row: El,
    sid: &str,
    ink: Color,
    selection: Color,
) -> El {
    row = single_number(meta, row);
    let Some(line) = meta.new_line else {
        return row;
    };
    let buffer = app.kernel.slots.get(&BUFFER);
    let file = &buffer.state.files()[meta.file];
    let split = buffer.state.mode() == DiffMode::Split;
    let Some(text) = code_text(&mut row, split) else {
        return row;
    };
    let wrap = buffer.state.wrap();
    let key = format!("{LINE_PREFIX}{}-{line}", meta.file);
    if meta.file == buffer.active
        && let Some(hunk) = &buffer.hunk
        && hunk.input.focused
        && let Some(range) = hunk.line(line)
    {
        let raw = &hunk.input.text[range.clone()];
        for &caret in &hunk.carets {
            append_selection(text, raw, wrap, range.clone(), caret, ink, selection);
        }
    } else if meta.file == buffer.active
        && let Some((selection_range, starts)) = &buffer.search_selection
        && let Some(raw) = file.text(Side::New)
    {
        let idx = line as usize - 1;
        if idx < starts.len() {
            let range = line_content(raw, starts, idx);
            append_selection(
                text,
                &raw[range.clone()],
                wrap,
                range,
                Caret::selection(selection_range.start, selection_range.end),
                ink,
                selection,
            );
        }
    }
    let view = std::mem::replace(text, rune::el()).key(key.clone());
    *text = if hunk_lines(file, line).is_some() {
        let sid = sid.to_owned();
        view.preserve_focus_on_press(true)
            .on_press(move |_: &mut App, tx: &mut Tx| {
                let Some(pt) = tx.press_point() else { return };
                if tx.press_clicks() > 1 {
                    return;
                }
                let sid = sid.clone();
                tx.text_offset_at(
                    key.clone(),
                    pt.window_x,
                    pt.window_y,
                    move |s: &mut App, shown, tx| {
                        let at = (line, shown.unwrap_or_default());
                        edit_range(s, &sid, meta.file, at, at, tx);
                    },
                );
            })
    } else {
        view
    };
    row
}

fn apply_hunk(app: &mut App, index: usize, tx: &mut Tx) {
    let buffer = app.kernel.slots.get_mut(&BUFFER);
    let Some(hunk) = &mut buffer.hunk else { return };
    let Some(original) = buffer.state.files()[buffer.active].text(Side::New) else {
        return;
    };
    let incoming = if hunk.crlf {
        hunk.input.text.replace('\n', "\r\n")
    } else {
        hunk.input.text.clone()
    };
    let Some(previous) = original.get(hunk.replaced.clone()) else {
        return;
    };
    if previous == incoming {
        return;
    }
    let mut next = original.to_owned();
    next.replace_range(hunk.replaced.clone(), &incoming);
    hunk.replaced.end = hunk.replaced.start + incoming.len();
    hunk.lines = line_starts(&hunk.input.text);
    hunk.carets = hunk.input.carets();
    buffer.update_file(&next);
    let edit = edit_target(app, "review", index, None);
    edit.replace_text(&next);
    notify_aux_or_changed(app, "review", index, tx);
    tx.instant();
}

pub(super) fn build(
    app: &App,
    a: &NodeArgs,
    edit: &TextEdit,
    index: usize,
    keys: Vec<HandedKey>,
) -> Option<El> {
    let path = a.string("codePath")?;
    let old = a.string("diffOriginal")?;
    let id = a.string("diffEditId")?;
    let sid = a.string("diffSessionId")?.to_owned();
    cx::read(Dep::DiffView(sid.clone()));
    let combined = a.flag("diffCombined");
    let expanded = a.flag("diffExpand");
    let reveal = a.number("diffReveal").unwrap_or_default() as u64;
    let mode = if a.flag("diffSplit") {
        DiffMode::Split
    } else {
        DiffMode::Unified
    };
    let wrap = a.flag("diffWrap");
    let current = app.kernel.slots.try_get(&BUFFER);
    let review = combined.then(|| diff::session_review(app, &sid)).flatten();
    let review_rev = review.map(|sr| sr.diffs.rev());
    let same = current.is_some_and(|b| b.session == sid && b.id == id && b.combined == combined
        && b.review_rev == review_rev);
    let sync = !same
        || current.is_some_and(|b| {
            b.expanded != expanded
                || b.reveal != reveal
                || b.state.mode() != mode
                || b.state.wrap() != wrap
                || b.state
                    .files()
                    .get(b.active)
                    .and_then(|f| f.text(Side::New))
                    != Some(edit.text.as_str())
        });
    if sync {
        let id = id.to_owned();
        let setup = (!same).then(|| {
            let mut files = review.map(|sr| sr.diffs.files().to_vec()).unwrap_or_default();
            for file in &mut files {
                file.strip_sources();
            }
            let active = FileDiff::from_texts(path, old, &edit.text);
            let at = files
                .iter()
                .position(|f| f.path() == path)
                .unwrap_or(files.len());
            if at == files.len() {
                files.push(active);
            } else {
                files[at] = active;
            }
            (files, at)
        });
        let contents = edit.text.clone();
        let (start, end) = edit.range();
        let (session, path) = (sid.clone(), path.to_owned());
        app.later(Box::new(move |app, tx| {
            let b = app.kernel.slots.get_or_default(&BUFFER);
            let mut pending = None;
            if let Some((files, at)) = setup {
                pending = b
                    .pending
                    .take()
                    .filter(|c| c.session == session && c.path == path);
                *b = Buffer {
                    session,
                    id,
                    state: DiffState::new(files),
                    active: at,
                    combined,
                    review_rev,
                    ..Default::default()
                };
            } else if b.id != id {
                return;
            }
            b.state.set_mode(mode);
            b.state.set_wrap(wrap);
            if b.expanded != expanded {
                b.expanded = expanded;
                b.state.set_gaps_expanded(expanded);
            }
            if b.state.files()[b.active].text(Side::New) != Some(contents.as_str()) {
                b.hunk = None;
                b.update_file(&contents);
            }
            let navigating = !same && combined && pending.is_none();
            if let Some(caret) = pending
                && b.place(caret.line, caret.start, caret.end, tx.mods())
            {
                b.reveal = reveal;
                tx.clear_text_selection();
                tx.focus_when_shown(INPUT, false);
            } else if b.reveal != reveal {
                b.reveal = reveal;
                b.hunk = None;
                b.search_selection = Some((start..end, line_starts(&contents)));
                b.state.invalidate_highlights();
                let line = 1 + contents[..start].matches('\n').count() as u32;
                b.state
                    .scroll_to_line(b.active, LineRef::new(Side::New, line), tx);
            } else if navigating {
                b.state.scroll_to_file(b.active, tx);
            }
            notify_aux_or_changed(app, "review", index, tx);
            tx.instant();
        }));
        if !same && current.is_none() {
            return Some(rune::el().grow(1.0));
        }
    }
    let current = current?;
    let p = pal(a.dark());
    let k = kit(&p);
    // The text input handles editing and shortcuts. Only its selection is painted in the diff rows.
    let input = current.hunk.as_ref().filter(|_| same).map(|hunk| {
        text_input(
            &hunk.input,
            rune::TextStyle::new(13.5, 440.0).mono().lh(20.0),
        )
        .key(INPUT)
        .label("Edit diff hunk")
        .absolute(0.0, 0.0)
        .size(1.0, 1.0)
        .focusable(true)
        .color(Color::TRANSPARENT)
        .caret(Color::TRANSPARENT, Color::TRANSPARENT)
        .spellcheck(false)
        .on_focus_change(|app: &mut App, focused, tx| {
            let b = app.kernel.slots.get_mut(&BUFFER);
            if let Some(h) = &mut b.hunk {
                h.input.focused = focused;
                b.state.invalidate_highlights();
                tx.instant();
            }
        })
        .return_inserts_newline(true)
        .on_edit_opt(rune::edit_access_opt(|app: &mut App| {
            app.kernel
                .slots
                .get_mut(&BUFFER)
                .hunk
                .as_mut()
                .map(|h| &mut h.input)
        }))
        .on_input_change(move |app: &mut App, tx| apply_hunk(app, index, tx))
        .on_input_paste(move |app: &mut App, content: &rune::ClipboardContent, tx| {
            let Some(h) = &mut app.kernel.slots.get_mut(&BUFFER).hunk else {
                return false;
            };
            let paste = content.text().replace("\r\n", "\n");
            if paste.is_empty() {
                return false;
            }
            h.input.insert_user(&paste);
            apply_hunk(app, index, tx);
            true
        })
        .on_input_selection(|app: &mut App, tx| {
            let buffer = app.kernel.slots.get_mut(&BUFFER);
            if let Some(h) = &mut buffer.hunk {
                h.carets = h.input.carets();
                buffer.state.invalidate_highlights();
            }
            tx.instant();
        })
    });
    let ink = p.text;
    let selection_sid = sid.clone();
    let selection = p.accent.alpha(if p.dark { 0.42 } else { 0.28 });
    let view = rune_kit::diff::DiffView::new(
        |app: &App| &app.kernel.slots.get(&BUFFER).state,
        |app: &mut App| &mut app.kernel.slots.get_mut(&BUFFER).state,
    )
    .key(VIEW)
    .focusable(true)
    .look(diff_look(&p, &k))
    .syntax_theme(
        p.syntax
            .syntax(SyntaxTheme::from_kit(&k), p.diff_add, p.diff_del),
    )
    .decorate_row(move |app, meta, row| decorate(app, meta, row, &sid, ink, selection))
    .on_select_event(|app, event, tx| {
        use rune_kit::diff::DiffSelectPhase;
        let range = match event.phase {
            DiffSelectPhase::Ended(Some(r)) | DiffSelectPhase::SingleLineReclick(r) => r,
            _ => return,
        };
        if !app.has_composer() {
            return;
        }
        let b = app.kernel.slots.get_mut(&BUFFER);
        let path = b.state.files()[range.file].path();
        let mut comment = format!("{path}:{}", range.start.line);
        if range.end.line != range.start.line {
            comment.push_str(&format!("-{}", range.end.line));
        }
        if range.start.side == Side::Old {
            comment.push_str(" (old)");
        }
        comment::open(app, comment, tx);
    })
    .build(app, &k)
    .on_selection_change(move |app: &mut App, change, tx| {
        selected(app, &selection_sid, change, tx)
    });
    Some(
        rune::col()
            .grow(1.0)
            .min_h(0.0)
            .child(view)
            .children(input)
            .children(comment::overlay(current, &p))
            .on_key_preview(move |app: &mut App, ev, tx: &mut Tx| {
                if let Some(handled) = comment::key(app, ev, tx) {
                    return handled;
                }
                let Some(name) = find_handed_key(&keys, ev) else {
                    return false;
                };
                notify_aux_or_key(app, "review", index, name, tx);
                true
            }),
    )
}
