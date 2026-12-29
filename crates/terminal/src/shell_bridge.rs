use super::blocks::History;
use super::{Key, KeyInput, TerminalModel, TerminalSnapshot, VtEvent, vt};
use crate::SelectionOp;
use base64::{
    Engine as _,
    prelude::{BASE64_STANDARD, BASE64_URL_SAFE_NO_PAD},
};
use rune_core::time::Instant;
use serde_json::Value;
use std::time::Duration;
#[path = "command_editor.rs"]
mod editor;

#[derive(Default)]
pub(super) struct Shell {
    phase: Phase,
    paint: Paint,
    cwd: String,
    pub(super) history: History,
}

#[derive(Default)]
enum Paint {
    #[default]
    Live,
    Submitting,
    QuickCommand { until: Instant },
    AwaitingPrompt,
    AwaitingBuffer,
    Redrawing,
}

#[derive(Default)]
enum Phase {
    #[default]
    Raw,
    Prompt(u64),
    Editing {
        row: u64,
        prompt_lines: Option<usize>,
        text: String,
        cursor: usize,
        editor: editor::Editor,
        menu: Menu,
        ghost: Option<String>,
    },
    Running,
}

#[derive(Default)]
enum Menu {
    #[default]
    Closed,
    Loading,
    Open {
        items: Vec<(String, usize)>,
        selected: usize,
    },
}

impl Shell {
    pub(super) fn held(&self) -> bool {
        match self.paint {
            Paint::Live => false,
            Paint::QuickCommand { until } => Instant::now() < until,
            _ => true,
        }
    }

    pub(super) fn hold_deadline(&self) -> Option<Instant> {
        match self.paint {
            Paint::QuickCommand { until } => Some(until),
            _ => None,
        }
    }

    pub(super) fn release(&mut self) {
        self.paint = Paint::Live;
    }

    pub(super) fn submit(&mut self) {
        if self.editing() {
            self.paint = Paint::Submitting;
        }
    }

    pub(super) fn painted(&mut self) {
        if matches!(self.paint, Paint::Redrawing) {
            self.release();
        }
    }

    fn finish_empty_submit(&mut self) {
        if matches!(self.paint, Paint::Submitting) {
            self.history.push("", String::new(), crate::CommandMark { exit: Some(0), ms: 0 });
        }
    }

    pub(super) fn receive(
        &mut self,
        frame: vt::IntegrationEvent,
        model: &mut TerminalModel,
        events: &mut Vec<VtEvent>,
    ) {
        let Ok(bytes) = BASE64_URL_SAFE_NO_PAD.decode(frame.payload) else {
            return;
        };
        let Ok(envelope) = serde_json::from_slice::<Value>(&bytes) else {
            return;
        };
        let data = &envelope["data"];
        if let Some(cwd) = data["current_directory"]
            .as_str()
            .filter(|cwd| cwd.len() <= 4096 && *cwd != self.cwd)
        {
            cwd.clone_into(&mut self.cwd);
            events.push(VtEvent::PwdChanged(self.cwd.clone()));
        }
        let row = || {
            let snap = model.screen_snapshot();
            snap.visible_row_start + snap.cursor_row as u64
        };
        let recovered = frame.name == "input-buffer" && !self.editing() && data["text"].is_string();
        if frame.name == "editor-ready" || recovered {
            self.finish_empty_submit();
            self.paint = if recovered { Paint::Redrawing } else { Paint::AwaitingBuffer };
            let at = match self.phase {
                Phase::Prompt(at) => at,
                _ if recovered => row().saturating_sub(data["prompt"].as_str().map_or(0, |p| p.matches('\n').count() as u64)),
                _ => row(),
            };
            self.phase = Phase::Editing {
                row: at,
                prompt_lines: None,
                text: String::new(),
                cursor: 0,
                editor: editor::Editor::default(),
                menu: Menu::Closed,
                ghost: None,
            };
        }
        match frame.name.as_str() {
            "prompt-start" => {
                self.finish_empty_submit();
                self.paint = Paint::AwaitingPrompt;
                self.phase = Phase::Prompt(row());
            }
            "input-buffer" => {
                if matches!(self.paint, Paint::Submitting) {
                    return;
                }
                if let Phase::Editing {
                    text,
                    menu,
                    cursor,
                    editor,
                    prompt_lines,
                    ghost,
                    ..
                } = &mut self.phase
                    && let Some(line) = data["text"].as_str()
                {
                    if matches!(self.paint, Paint::AwaitingBuffer) {
                        self.paint = Paint::Redrawing;
                    }
                    *prompt_lines = data["prompt"]
                        .as_str()
                        .map(|prompt| prompt.matches('\n').count());
                    let at = data["cursor"].as_u64().map_or_else(
                        || line.chars().count(),
                        |n| (n as usize).min(line.chars().count()),
                    );
                    if line != text || at != *cursor {
                        if line != text {
                            editor.clear();
                        }
                        *menu = Menu::Closed;
                        *cursor = at;
                        line.clone_into(text);
                    }
                    *ghost = if !line.is_empty() && !line.contains(['\n', '\r']) && at == line.chars().count()
                        && editor.selection(line).is_none() && data["keymap"] != "vicmd"
                    {
                        [data["suggestion"].as_str(), self.history.suggestion(line)].into_iter().flatten()
                            .find(|s| s.starts_with(line) && s.len() > line.len() && !s.chars().any(char::is_control))
                            .map(str::to_owned)
                    } else {
                        None
                    };
                }
            }
            "completions" => {
                let Phase::Editing { text, menu, .. } = &mut self.phase else {
                    return;
                };
                if data["text"].as_str() != Some(text.as_str()) || matches!(menu, Menu::Closed) {
                    return;
                }
                if data["append"] != true {
                    *menu = Menu::Open {
                        items: Vec::new(),
                        selected: 0,
                    };
                }
                let Menu::Open { items, .. } = menu else {
                    return;
                };
                for item in data["items"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .take(128 - items.len())
                {
                    let Some(value) = item["text"].as_str().filter(|v| v.len() <= 2048) else {
                        continue;
                    };
                    let len = value.chars().count();
                    let cursor = item["cursor"].as_u64().map_or(len, |n| len.min(n as usize));
                    items.push((value.to_owned(), cursor));
                }
                if items.is_empty() && data["more"] != true {
                    *menu = Menu::Closed;
                }
            }
            "command-start" => {
                // Terminaste keeps the input in place for commands that finish within 200 ms.
                self.paint = if matches!(self.paint, Paint::Submitting) {
                    Paint::QuickCommand { until: Instant::now() + Duration::from_millis(200) }
                } else {
                    Paint::Live
                };
                model.restore_blocks(Vec::new());
                if let Some(command) = data["command"].as_str() {
                    model.start_integrated_command(command.to_owned());
                }
                self.phase = Phase::Running;
            }
            "command-end" => {
                self.paint = Paint::AwaitingPrompt;
                if let Phase::Running = self.phase {
                    let exit = data["exit_code"].as_i64().and_then(|v| v.try_into().ok());
                    let ms = data["duration_ms"]
                        .as_u64()
                        .unwrap_or(0)
                        .min(u32::MAX as u64) as u32;
                    model.finish_running_command(
                        data["exit_code"].as_i64().unwrap_or_default() as i32
                    );
                    if let Some(block) = model.command_block(0) {
                        if exit == Some(0) && block.command.trim() == "clear" {
                            self.history = History::default();
                        } else {
                            self.history.push(&block.command, block.output, crate::CommandMark { exit, ms });
                        }
                    }
                    model.restore_blocks(Vec::new());
                }
                self.phase = Phase::Raw;
            }
            _ => {}
        }
    }

    pub(super) fn menu_visible(&self) -> bool {
        matches!(
            self.phase,
            Phase::Editing {
                menu: Menu::Open { .. } | Menu::Loading,
                ..
            }
        )
    }

    pub(super) fn key(&mut self, key: &KeyInput) -> Option<Vec<u8>> {
        let Phase::Editing {
            menu,
            text,
            cursor,
            editor,
            ghost,
            ..
        } = &mut self.phase
        else {
            return None;
        };
        // Modifier and other non-editing keys need not trigger another shell report.
        // Keep the preview until the buffer changes, the user accepts it or dismisses it.
        if matches!(menu, Menu::Closed)
            && let Some(bytes) = editor.key(text, *cursor, key)
        {
            *menu = Menu::Closed;
            return Some(bytes);
        }
        if key.ctrl
            && (matches!(key.text.as_deref(), Some("r" | "\x12"))
                || matches!(key.unshifted_codepoint, Some(114 | 18)))
        {
            *menu = Menu::Loading;
            return Some(b"\x1b[94~".to_vec());
        }
        if key.ctrl || key.alt {
            *menu = Menu::Closed;
            return None;
        }
        if key.key == Key::Escape {
            *ghost = None;
            *menu = Menu::Closed;
            return Some(Vec::new());
        }
        if matches!(menu, Menu::Loading) && matches!(key.key, Key::ArrowUp | Key::ArrowDown | Key::ArrowRight | Key::Tab | Key::Enter) {
            if key.key == Key::ArrowRight { *menu = Menu::Closed; }
            return Some(Vec::new());
        }
        if let Menu::Open { items, selected } = menu {
            match key.key {
                Key::ArrowDown | Key::ArrowUp => {
                    let delta = if key.key == Key::ArrowUp { 1 } else { -1 };
                    if let Some(next) = selected
                        .checked_add_signed(delta)
                        .filter(|i| *i < items.len())
                    {
                        *selected = next;
                    } else {
                        *menu = Menu::Closed;
                    }
                    return Some(Vec::new());
                }
                Key::Enter | Key::Tab | Key::ArrowRight if !key.shift && !key.cmd => {
                    let Some((line, cursor)) = items.get(*selected) else { return Some(Vec::new()) };
                    let bytes = replace(line, *cursor);
                    *menu = Menu::Closed;
                    return Some(bytes);
                }
                _ => {}
            }
        }
        if key.key == Key::ArrowUp && !key.shift {
            *menu = Menu::Loading;
            return Some(b"\x1b[94~".to_vec());
        }
        if key.key == Key::Tab && !key.shift {
            *menu = Menu::Loading;
            return Some(b"\x1b[97~".to_vec());
        }
        *menu = Menu::Closed;
        if matches!(key.key, Key::ArrowUp | Key::ArrowDown) {
            return Some(Vec::new());
        }
        if key.shift && key.key == Key::Enter {
            let mut line = text.clone();
            let at = text
                .char_indices()
                .nth(*cursor)
                .map_or(text.len(), |(at, _)| at);
            line.insert(at, '\n');
            return Some(replace(&line, *cursor + 1));
        }
        if key.key == Key::ArrowRight
            && *cursor == text.chars().count()
            && !key.shift && !key.cmd
            && let Some(line) = ghost.take()
        {
            return Some(replace(&line, line.chars().count()));
        }
        if key.key == Key::Enter {
            self.submit();
        }
        None
    }

    pub(super) fn editing(&self) -> bool {
        matches!(self.phase, Phase::Editing { .. })
    }

    pub(super) fn project(
        &mut self,
        snap: &mut TerminalSnapshot,
        view: &mut vt::TerminalSnapshot,
        offset: &mut usize,
    ) {
        snap.empty_prompt = matches!(&self.phase, Phase::Editing { text, menu: Menu::Closed, .. } if text.is_empty());
        snap.pwd.clone_from(&self.cwd);
        if let Phase::Editing {
            row,
            prompt_lines,
            text,
            cursor,
            menu,
            editor,
            ghost,
        } = &mut self.phase
        {
            let mut first =
                (row.saturating_sub(view.visible_row_start) as usize).min(view.cursor_row);
            // A resize can reflow the old prompt above the shell's freshly redrawn one.
            if let Some(lines) = *prompt_lines {
                let start = editor::input_start(view, text, *cursor);
                first = first.max(start.saturating_sub(lines));
            }
            let mut col = view.cursor_col;
            let mut after = 0;
            for ch in text.chars().skip(*cursor) {
                let row = (view.cursor_row + after).min(view.rows - 1);
                col += if view.cells[row][col.min(view.cols - 1)].width
                    == vt::TerminalCellWidth::Wide
                {
                    2
                } else {
                    1
                };
                if ch == '\n' || col >= view.cols {
                    after += 1;
                    col = 0;
                }
            }
            let end = (view.cursor_row + after + 1).min(view.rows);
            let input = end - first;
            let shift = view.rows - end;
            view.cells.rotate_right(shift);
            view.row_wrapped.rotate_right(shift);
            view.cursor_row += shift;
            snap.input_row = Some((view.rows - input) as u16);
            self.history.compose(view, snap, input, offset, None);
            editor.layout(view, text, *cursor, snap);
            let preview = match menu {
                Menu::Open { items, selected } => items.get(*selected).map(|item| item.0.as_str()),
                Menu::Closed if *cursor == text.chars().count() => ghost.as_deref(),
                _ => None,
            };
            if let Some(line) = preview {
                editor.preview(text, line, view, snap);
            }
        }
        if let Phase::Editing {
            menu: Menu::Open { items, selected },
            ..
        } = &self.phase
            && !items.is_empty()
        {
            let start = selected.saturating_sub(13);
            snap.suggestions = Some((
                items
                    .iter()
                    .skip(start)
                    .take(14)
                    .map(|(s, _)| s.clone())
                    .collect(),
                selected - start,
            ));
        } else if matches!(
            self.phase,
            Phase::Editing {
                menu: Menu::Loading,
                ..
            }
        ) {
            snap.suggestions = Some((vec!["Loading…".into()], 0));
        }
    }

    pub(super) fn selection(&self) -> Option<&str> {
        let Phase::Editing { editor, text, .. } = &self.phase else {
            return None;
        };
        editor.selection(text)
    }

    pub(super) fn paste(&mut self, insert: &str) -> Option<Vec<u8>> {
        let Phase::Editing {
            text, editor, menu, ..
        } = &mut self.phase
        else {
            return None;
        };
        *menu = Menu::Closed;
        editor.paste(text, insert)
    }

    pub(super) fn clear_selection(&mut self) {
        if let Phase::Editing { editor, .. } = &mut self.phase {
            editor.clear();
        }
    }

    pub(super) fn select(&mut self, op: SelectionOp) -> Option<Vec<u8>> {
        let Phase::Editing {
            editor,
            text,
            cursor,
            menu,
            ..
        } = &mut self.phase
        else {
            return None;
        };
        if let SelectionOp::SuggestionScroll(delta) = op {
            let Menu::Open { items, selected } = menu else {
                return None;
            };
            *selected = selected
                .saturating_add_signed(delta)
                .min(items.len().saturating_sub(1));
            return Some(Vec::new());
        }
        if let SelectionOp::Suggestion(index) = op {
            let Menu::Open { items, selected } = menu else {
                return None;
            };
            let (line, at) = items.get(selected.saturating_sub(13) + index)?;
            let bytes = replace(line, *at);
            *menu = Menu::Closed;
            return Some(bytes);
        }
        let bytes = editor.select(text, *cursor, op)?;
        *menu = Menu::Closed;
        Some(bytes)
    }
}

fn replace(line: &str, cursor: usize) -> Vec<u8> {
    let payload = format!("{cursor};1;{}", BASE64_STANDARD.encode(line));
    if payload.len() > 65536 {
        return Vec::new();
    }
    format!("\x1b[99~{:08x}{payload}\x1b[98~", payload.len()).into_bytes()
}
