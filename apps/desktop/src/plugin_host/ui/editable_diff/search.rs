use super::{BUFFER, Buffer, append_selection, code_text};
use crate::App;
use rune::{Caret, Color, El, Tx};
use rune_kit::diff::{DiffMode, DiffRowMeta, LineRef, Side};

fn current<'a>(app: &'a App, sid: &str) -> Option<&'a Buffer> {
    app.kernel
        .slots
        .try_untracked(&BUFFER)
        .filter(|b| b.session == sid && b.combined)
}

pub(in crate::plugin_host) fn visible(app: &App, sid: &str) -> Option<String> {
    let state = &current(app, sid)?.state;
    Some(state.files().get(state.visible_file())?.path().to_owned())
}

// Read the virtual row list, including offscreen hunks but excluding folded gaps and files.
pub(in crate::plugin_host) fn rows(app: &App, sid: &str) -> String {
    let Some(b) = current(app, sid) else {
        return String::new();
    };
    let state = &b.state;
    let mut files: Vec<_> = state
        .files()
        .iter()
        .map(|f| (f.path(), Vec::new()))
        .collect();
    let mut bytes = 0;
    for i in 0..state.row_count() {
        let Some(row) = state.row_meta(i) else {
            continue;
        };
        // Revealing a whole-file hit can open a gap. It remains outside the hunk scope.
        if let Some(line) = row.new_line
            && super::hunk_lines(&state.files()[row.file], line).is_none()
        {
            continue;
        }
        let get = |side, line| state.line_text(row.file, LineRef::new(side, line));
        let new = row.new_line.and_then(|n| get(Side::New, n));
        let old = row.old_line.and_then(|n| get(Side::Old, n));
        for (removed, number, text) in [(true, row.old_line, old), (false, row.new_line, new)] {
            if removed && old == new {
                continue;
            }
            if let (Some(line), Some(raw)) = (number, text) {
                bytes += raw.len() + 24;
                if bytes > 8 * 1024 * 1024 {
                    return String::new();
                }
                files[row.file]
                    .1
                    .push((line, removed, raw.trim_end_matches('\r')));
            }
        }
    }
    serde_json::to_string(&files).unwrap_or_default()
}

#[derive(serde::Deserialize)]
pub(super) struct Match {
    path: String,
    line: u32,
    removed: bool,
    start: usize,
    end: usize,
    content: Option<String>,
}

pub(in crate::plugin_host) fn reveal(app: &mut App, sid: &str, raw: &str, tx: &mut Tx) {
    if current(app, sid).is_none() || app.active_session_id() != Some(sid) {
        return;
    }
    let b = app.kernel.slots.get_mut(&BUFFER);
    b.found = None;
    b.state.invalidate_highlights();
    tx.instant();
    let Ok(mut hit) = serde_json::from_str::<Match>(raw) else {
        return;
    };
    let Some(file) = b.state.file_index(&hit.path) else {
        return;
    };
    let side = if hit.removed { Side::Old } else { Side::New };
    if let Some(content) = hit.content.take()
        && b.state.files()[file].text(side).is_none()
    {
        b.state.attach_file_text(file, content);
    }
    let at = LineRef::new(side, hit.line);
    b.state.scroll_to_line(file, at, tx);
    if let Some(line) = b.state.line_text(file, at) {
        hit.start = byte(line, hit.start);
        hit.end = byte(line, hit.end);
        b.found = Some(hit);
    }
}

fn byte(text: &str, units: usize) -> usize {
    let mut offset = 0;
    for (i, ch) in text.char_indices() {
        if offset >= units {
            return i;
        }
        offset += ch.len_utf16();
    }
    text.len()
}

pub(super) fn highlight(b: &Buffer, meta: DiffRowMeta, row: &mut El, ink: Color, selection: Color) {
    let Some(hit) = &b.found else { return };
    let (side, number) = if hit.removed {
        (Side::Old, meta.old_line)
    } else {
        (Side::New, meta.new_line)
    };
    if number != Some(hit.line) || b.state.files()[meta.file].path() != hit.path {
        return;
    }
    let Some(raw) = b.state.line_text(meta.file, LineRef::new(side, hit.line)) else {
        return;
    };
    if let Some(text) = code_text(row, b.state.mode() == DiffMode::Split, side) {
        append_selection(
            text,
            raw,
            b.state.wrap(),
            0..raw.len(),
            Caret::selection(hit.start, hit.end),
            ink,
            selection,
        );
    }
}
