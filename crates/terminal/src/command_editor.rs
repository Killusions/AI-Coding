use super::{Key, KeyInput, SelectionOp, TerminalSnapshot, replace, vt};

#[derive(Default)]
pub(super) struct Editor {
    positions: Vec<(usize, usize)>,
    selection: Option<(usize, usize)>,
    preferred_column: Option<usize>,
}

fn byte(text: &str, at: usize) -> usize {
    text.char_indices().nth(at).map_or(text.len(), |(i, _)| i)
}

pub(super) fn input_start(view: &vt::TerminalSnapshot, text: &str, cursor: usize) -> usize {
    let mut row = view.cursor_row;
    let mut col = view.cursor_col;
    for ch in text[..byte(text, cursor)].chars().rev() {
        if ch == '\n' || col == 0 {
            if row == 0 {
                break;
            }
            row -= 1;
            col = view.cols;
            if ch == '\n' {
                col = view.cells[row]
                    .iter()
                    .rposition(|cell| !cell.text.trim().is_empty())
                    .map_or(0, |i| i + 1);
                continue;
            }
        }
        col -= 1;
        if view.cells[row][col].width == vt::TerminalCellWidth::Spacer {
            col = col.saturating_sub(1);
        }
    }
    row
}

impl Editor {
    pub(super) fn clear(&mut self) {
        self.selection = None;
        self.preferred_column = None;
    }

    pub(super) fn selection<'a>(&self, text: &'a str) -> Option<&'a str> {
        let (a, b) = self.selection?;
        (a != b).then(|| &text[byte(text, a.min(b))..byte(text, a.max(b))])
    }

    pub(super) fn layout(
        &mut self,
        view: &mut vt::TerminalSnapshot,
        text: &str,
        cursor: usize,
        snap: &mut TerminalSnapshot,
    ) {
        self.positions.clear();
        if text.len() > 49140 {
            self.positions.shrink_to(4096);
            return;
        }
        self.positions.shrink_to(4096.max(text.len()));
        let first = usize::from(snap.input_row.unwrap_or_default());
        let mut pos = (view.cursor_row, view.cursor_col);
        let back = |(row, col): (usize, usize)| {
            if col > 0 {
                (row, col - 1)
            } else if row > first {
                (row - 1, view.cols - 1)
            } else {
                (first, 0)
            }
        };
        for ch in text[..byte(text, cursor)].chars().rev() {
            pos = back(pos);
            if ch == '\n' {
                pos.0 = pos
                    .0
                    .saturating_sub(usize::from(pos.1 != view.cols - 1))
                    .max(first);
                pos.1 = view.cells[pos.0]
                    .iter()
                    .rposition(|c| !c.text.trim().is_empty())
                    .map_or(0, |i| (i + 1).min(view.cols - 1));
            } else if view.cells[pos.0][pos.1].width == vt::TerminalCellWidth::Spacer {
                pos = back(pos);
            }
            self.positions.push(pos);
        }
        self.positions.reverse();
        pos = (view.cursor_row, view.cursor_col);
        self.positions.push(pos);
        for ch in text.chars().skip(cursor) {
            pos.1 += if view.cells[pos.0][pos.1].width == vt::TerminalCellWidth::Wide {
                2
            } else {
                1
            };
            if ch == '\n' || pos.1 >= view.cols {
                pos = ((pos.0 + 1).min(view.rows - 1), 0);
            }
            self.positions.push(pos);
        }
        if let Some((a, b)) = self.selection
            && a != b
            && let (Some(&(r, c)), Some(&(end, col))) =
                (self.positions.get(a.min(b)), self.positions.get(a.max(b)))
        {
            let point = |row: usize, col| vt::TerminalPoint {
                row: view.visible_row_start + row as u64,
                col,
            };
            view.selection = Some(vt::TerminalSelection {
                anchor: point(r, c),
                focus: point(end, col),
            });
            snap.ghost = None;
            view.cursor_visible = false;
        }
    }

    pub(super) fn preview(&self, text: &str, line: &str, view: &mut vt::TerminalSnapshot, snap: &mut TerminalSnapshot) {
        if self.selection(text).is_some() || snap.focused_block.is_some() || text == line {
            return;
        }
        let common = text.chars().zip(line.chars()).take_while(|(a, b)| a == b).count();
        let Some(&(row, col)) = self.positions.get(common) else { return };
        let Some(&(last, end)) = self.positions.last() else { return };
        // Preview only in the projected frame. Escape restores the shell's unchanged buffer.
        for y in row..=last {
            let start = if y == row { col } else { 0 };
            let stop = if y == last { end } else { view.cols };
            if let Some(cells) = view.cells[y].get_mut(start..stop) {
                cells.fill((&vt::TerminalCell::default()).into());
            }
        }
        view.cursor_row = row;
        view.cursor_col = col;
        snap.ghost = Some(line[byte(line, common)..].replace(['\n', '\r'], " "));
    }

    pub(super) fn select(&mut self, text: &str, cursor: usize, op: SelectionOp) -> Option<Vec<u8>> {
        let count = text.chars().count();
        let (anchor, focus) = self.selection.unwrap_or((cursor, cursor));
        let (start, end) = match op {
            SelectionOp::All if count > 0 => (0, count),
            SelectionOp::Nudge { dx, dy: 0 } if self.selection.is_some() => {
                (anchor, focus.saturating_add_signed(dx as isize).min(count))
            }
            SelectionOp::Editor {
                row,
                col,
                clicks,
                extend,
                ..
            } => {
                self.preferred_column = None;
                let i = self
                    .positions
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, (r, c))| (r.abs_diff(row.into()), c.abs_diff(col.into())))?
                    .0;
                if extend {
                    (anchor, i)
                } else if clicks >= 2 {
                    let boundary = |c: &char| {
                        if clicks == 2 {
                            !c.is_whitespace()
                        } else {
                            *c != '\n'
                        }
                    };
                    let (left, right) = text.split_at(byte(text, i));
                    (
                        i - left.chars().rev().take_while(boundary).count(),
                        i + right.chars().take_while(boundary).count(),
                    )
                } else {
                    (i, i)
                }
            }
            _ => return None,
        };
        self.selection = Some((start, end));
        Some(if start == end && cursor != end && matches!(op, SelectionOp::Editor { commit: true, .. }) {
            replace(text, end)
        } else {
            Vec::new()
        })
    }

    pub(super) fn key(&mut self, text: &str, cursor: usize, key: &KeyInput) -> Option<Vec<u8>> {
        if !key.alt && !key.ctrl && !key.cmd && matches!(key.key, Key::ArrowUp | Key::ArrowDown) {
            let (anchor, focus) = self.selection.unwrap_or((cursor, cursor));
            let &(row, col) = self.positions.get(focus)?;
            let target = row.checked_add_signed(if key.key == Key::ArrowUp { -1 } else { 1 })?;
            let preferred = self.preferred_column.unwrap_or(col);
            let (at, _) = self
                .positions
                .iter()
                .enumerate()
                .filter(|(_, (r, _))| *r == target)
                .min_by_key(|(_, (_, c))| c.abs_diff(preferred))?;
            self.preferred_column = Some(preferred);
            self.selection = Some((if key.shift { anchor } else { at }, at));
            return Some(replace(text, at));
        }
        self.preferred_column = None;
        if key.cmd && key.key == Key::Backspace {
            self.clear();
            return Some(replace(&text[byte(text, cursor)..], 0));
        }
        if !key.alt && !key.ctrl && matches!(key.key, Key::ArrowLeft | Key::ArrowRight | Key::Home | Key::End) {
            let (anchor, focus) = self.selection.unwrap_or((cursor, cursor));
            let at = match key.key {
                Key::ArrowLeft if key.cmd => 0,
                Key::ArrowRight if key.cmd => text.chars().count(),
                Key::Home => text[..byte(text, focus)].rsplit(['\n', '\r']).next()
                    .map_or(0, |line| focus.saturating_sub(line.chars().count())),
                Key::End => focus + text[byte(text, focus)..].chars().take_while(|c| !matches!(c, '\n' | '\r')).count(),
                Key::ArrowLeft if key.shift => focus.saturating_sub(1),
                Key::ArrowRight if key.shift => (focus + 1).min(text.chars().count()),
                Key::ArrowLeft if anchor != focus => anchor.min(focus),
                Key::ArrowRight if anchor != focus => anchor.max(focus),
                _ => {
                    self.selection = None;
                    return None;
                }
            };
            self.selection = key.shift.then_some((anchor, at));
            return Some(replace(text, at));
        }
        let (a, b) = self.selection.take()?;
        if a == b || key.ctrl || key.alt {
            return None;
        }
        let insert = match key.key {
            Key::Backspace | Key::Delete => "",
            Key::Escape => return Some(Vec::new()),
            Key::Enter => return None,
            _ => key.text.as_deref()?,
        };
        Some(Self::splice(text, a, b, insert))
    }

    pub(super) fn paste(&mut self, text: &str, insert: &str) -> Option<Vec<u8>> {
        let (a, b) = self.selection.take()?;
        (a != b).then(|| Self::splice(text, a, b, insert))
    }

    fn splice(text: &str, a: usize, b: usize, insert: &str) -> Vec<u8> {
        let mut next = text.to_owned();
        next.replace_range(byte(text, a.min(b))..byte(text, a.max(b)), insert);
        replace(&next, a.min(b) + insert.chars().count())
    }
}
