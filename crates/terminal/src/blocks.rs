use super::{TerminalModel, TerminalSnapshot, vt};
use crate::CommandMark;
use std::{collections::VecDeque, sync::Arc};

#[derive(Default)]
pub(super) struct History {
    entries: VecDeque<Entry>,
    bytes: usize,
    layout: Option<Box<Layout>>,
}

struct Entry {
    command: Arc<str>,
    output: Box<str>,
    plain: Arc<str>,
    mark: CommandMark,
}

struct Layout {
    size: (usize, usize),
    screen: TerminalModel,
    headers: Vec<u64>,
    live: Option<(u64, String)>,
}

impl History {
    pub(super) fn push(&mut self, command: &str, mut output: String, mark: CommandMark) {
        output.truncate(output.trim_end_matches(['\r', '\n']).len());
        if output.len() > 512 * 1024 {
            let start = output.ceil_char_boundary(output.len() - 512 * 1024);
            output.replace_range(..start, "…\n");
        }
        if command.len() > 65536 {
            return;
        }
        let mut plain = String::new();
        let mut chars = output.chars();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                if chars.next() == Some('[') {
                    chars.by_ref().find(|c| ('@'..='~').contains(c));
                }
            } else if !c.is_control() || matches!(c, '\n' | '\t') {
                plain.push(c);
            }
        }
        self.bytes += command.len() + output.len() + plain.len();
        self.entries.push_back(Entry {
            command: command.into(),
            output: output.into(),
            plain: plain.into(),
            mark,
        });
        while self.entries.len() > 512 || self.bytes > 2 * 1024 * 1024 {
            if let Some(old) = self.entries.pop_front() {
                self.bytes -= old.command.len() + old.output.len() + old.plain.len();
            }
        }
        self.layout = None;
    }

    pub(super) fn suggestion(&self, prefix: &str) -> Option<&str> {
        if prefix.is_empty() {
            return None;
        }
        self.entries
            .iter()
            .rev()
            .map(|e| e.command.as_ref())
            .find(|s| s.starts_with(prefix) && s.len() > prefix.len() && !s.contains('\n'))
    }

    pub(super) fn screen(&self) -> Option<&TerminalModel> {
        self.layout.as_ref().map(|l| &l.screen)
    }

    pub(super) fn screen_mut(&mut self) -> Option<&mut TerminalModel> {
        self.layout.as_mut().map(|l| &mut l.screen)
    }

    pub(super) fn rows(&self) -> Option<usize> {
        self.layout.as_ref().map(|l| l.size.1)
    }

    pub(super) fn compose(
        &mut self,
        view: &mut vt::TerminalSnapshot,
        snap: &mut TerminalSnapshot,
        input: usize,
        offset: &mut usize,
        running: Option<vt::CommandBlock>,
    ) {
        let size = (view.cols, view.rows - input);
        if size.1 == 0 {
            return;
        }
        if self.layout.as_ref().is_none_or(|layout| {
            layout.size != size
                || match (&layout.live, &running) {
                    (Some((_, previous)), Some(block)) => !block.output.starts_with(previous),
                    (None, None) => false,
                    _ => true,
                }
        }) {
            let mut screen =
                TerminalModel::new(size.0, size.1, (100_000 / size.0).clamp(100, 2000));
            screen.set_default_colors(super::native(snap.fg), super::native(snap.bg));
            screen.process_bytes(format!("\x1b[20h\x1b[{};1H", size.1).as_bytes());
            let mut headers = Vec::with_capacity(self.entries.len());
            for (index, entry) in self.entries.iter().enumerate() {
                headers.push(screen.visible_row_start() + size.1 as u64 - 1);
                render_command(&mut screen, &entry.command);
                if !entry.output.is_empty() {
                    screen.process_bytes(b"\r\n");
                    screen.process_bytes(entry.output.as_bytes());
                }
                screen.process_bytes(b"\x1b[0m\r\n");
                if index + 1 < self.entries.len() || running.is_some() {
                    screen.process_bytes(b"\r\n");
                }
            }
            let live = running.as_ref().map(|block| {
                let row = screen.visible_row_start() + size.1 as u64 - 1;
                render_command(&mut screen, &block.command);
                (row, String::new())
            });
            self.layout = Some(Box::new(Layout {
                live,
                screen,
                size,
                headers,
            }));
        }
        let Some(layout) = &mut self.layout else {
            return;
        };
        if let (Some((_, previous)), Some(block)) = (&mut layout.live, running) {
            if previous.is_empty() && !block.output.is_empty() {
                layout.screen.process_bytes(b"\r\n");
            }
            layout
                .screen
                .process_bytes(&block.output.as_bytes()[previous.len()..]);
            *previous = block.output;
        }
        *offset = (*offset).min(layout.screen.scrollback_len());
        let history = layout.screen.snapshot_scrolled(*offset);
        let top = history.visible_row_start;
        if let Some((row, _)) = &layout.live {
            view.cursor_visible = false;
            if let Some(y) = row.checked_sub(top).filter(|y| *y < size.1 as u64) {
                snap.marks
                    .push((y as u16, CommandMark { exit: None, ms: 0 }));
            }
        }
        for (&row, entry) in layout.headers.iter().zip(&self.entries).rev() {
            let Some(y) = row.checked_sub(top) else { break };
            if y < size.1 as u64 {
                snap.marks.push((y as u16, entry.mark));
                snap.commands
                    .push((y as u16, entry.command.clone(), entry.plain.clone()));
            }
        }
        snap.marks.reverse();
        snap.commands.reverse();
        view.visible_row_start = top;
        view.selection = history.selection;
        view.link_ranges = history.link_ranges;
        view.cells.splice(..size.1, history.cells);
        view.row_wrapped.splice(..size.1, history.row_wrapped);
    }
}

fn render_command(screen: &mut TerminalModel, command: &str) {
    screen.process_bytes("› ".as_bytes());
    for (i, line) in command.lines().enumerate() {
        if i > 0 {
            screen.process_bytes(b"\r\n  ");
        }
        screen.process_bytes(line.replace(['\r', '\x1b'], " ").as_bytes());
    }
}
