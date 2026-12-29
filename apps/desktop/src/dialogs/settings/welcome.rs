use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};

use opencode_kernel::{AppOverlays, Slot};
use opencode_ui::scroller::scroller;
use rune::{Cx, El, TextStyle, Tx, col, row, spacer, text};
use session_view::dialog::DialogSize;
use session_view::dock::{Variant, button};

use super::{StartIn, Worktree, WorktreeBase, list, pages, setting, switch};
use crate::App;
use crate::widgets::{self, DialogKind, Fit};

mod imports;

pub(super) const ID: &str = "dialog.welcome";
const NS: &str = "opencode.global.dat";
const DONE: &str = "welcome.complete";
const TREES: &str = "welcome.worktrees";
pub(super) static STATE: Slot<State> = Slot::new();
static CLAIMED: AtomicBool = AtomicBool::new(false);
type Trees = BTreeMap<String, String>;

#[derive(Default)]
pub(super) enum State {
    #[default]
    Waiting,
    Open(Vec<(&'static str, Trees)>),
    Closed,
}

enum Event {
    Show,
    Found(Vec<(&'static str, Trees)>),
    Close,
}

fn step(state: &mut State, event: Event) {
    match (&*state, event) {
        (State::Waiting, Event::Show) => *state = State::Open(Vec::new()),
        (State::Open(_), Event::Found(sources)) => *state = State::Open(sources),
        (_, Event::Close) => *state = State::Closed,
        _ => {}
    }
}

pub(super) fn visible(s: &App) -> bool {
    matches!(s.kernel.slots.untracked(&STATE), State::Open(_))
}

pub(super) fn poll(s: &mut App) -> bool {
    if !matches!(s.kernel.slots.untracked(&STATE), State::Waiting) {
        return false;
    }
    let preview = cfg!(debug_assertions) && std::env::var_os("KAC_PREVIEW_WELCOME").is_some();
    if !preview && (!s.persists() || !crate::storage::is_ready() || !s.live()) {
        return false;
    }
    if !s.kernel.overlays.is_empty() {
        return false;
    }
    if !preview
        && (crate::storage::json(NS, DONE).is_some_and(|v| v == true)
            || CLAIMED.swap(true, Ordering::Relaxed))
    {
        step(s.kernel.slots.get_mut(&STATE), Event::Close);
        return false;
    }
    step(s.kernel.slots.get_mut(&STATE), Event::Show);
    AppOverlays::on_overlay_opened(s, ID, None);
    pages::computer_use::refresh(s);
    if !preview {
        let deliver = s.deliverer();
        std::thread::spawn(move || {
            let sources = imports::discover();
            deliver(Box::new(move |s, _| {
                step(s.kernel.slots.get_mut(&STATE), Event::Found(sources));
            }));
        });
    }
    true
}

pub(super) fn finish(s: &mut App, tx: &mut Tx) {
    step(s.kernel.slots.get_mut(&STATE), Event::Close);
    if s.persists() {
        crate::storage::set_json(NS, DONE, &true.into());
    }
    AppOverlays::on_overlay_closed(s, ID);
    tx.instant();
}

pub(super) fn render(s: &App, cx: &mut Cx<App>) -> Vec<El> {
    let State::Open(sources) = s.kernel.slots.get(&STATE) else {
        return vec![];
    };
    let p = &crate::palette::pal(s.dark(cx));
    let win = widgets::dialog_window(cx, s.effective_zoom());
    let new = s.settings.worktree == Worktree::New && s.settings.start_in == StartIn::Project;
    let origin = s.settings.worktree_base == WorktreeBase::Origin;
    let computer = s.settings.computer_use;
    let (about, control) = pages::computer_use::controls(
        s,
        p,
        switch(p, "welcome-use", computer).on_press(move |s: &mut App| {
            s.change_settings(|v| v.computer_use = !computer);
        }),
        "Let the agent see and control your Mac with approval per thread.",
    );
    let mut rows = vec![
        setting(
            p,
            "welcome-worktrees",
            "New worktree for each thread",
            "Keep changes separate in a fresh checkout of the current project.",
            switch(p, "welcome-new", new).on_press(move |s: &mut App| {
                s.change_settings(|v| {
                    v.worktree = if new {
                        Worktree::Default
                    } else {
                        Worktree::New
                    };
                    v.start_in = StartIn::Project;
                })
            }),
        ),
        setting(
            p,
            "welcome-base",
            "Start from origin/main",
            "Use the remote main branch as the base for new worktrees.",
            switch(p, "welcome-origin", origin).on_press(move |s: &mut App| {
                s.change_settings(|v| {
                    v.worktree_base = if origin {
                        WorktreeBase::Automatic
                    } else {
                        WorktreeBase::Origin
                    };
                })
            }),
        ),
        pages::roles::default_model_row(s, p),
        setting(p, "welcome-computer", "Computer Use", &about, control),
    ];
    for (i, (name, trees)) in sources.iter().enumerate() {
        let key = format!("welcome-import-{i}");
        let count = trees.len();
        rows.push(setting(
            p,
            &key,
            &format!("Worktrees from {name}"),
            &format!(
                "Link {count} worktrees to their projects. No threads or settings are copied."
            ),
            button(
                p,
                &format!("{key}-apply"),
                "Import",
                Variant::Ghost,
                None,
                true,
            )
            .on_press(move |s: &mut App, _: &mut Tx| {
                if let State::Open(sources) = s.kernel.slots.get_mut(&STATE)
                    && i < sources.len()
                {
                    let (_, trees) = sources.remove(i);
                    imports::merge(trees);
                }
            }),
        ));
    }
    let actions = setting(
        p,
        "welcome-actions",
        "Actions",
        "Run a saved command like a build or dev server from the thread header. Add one for all projects, or customize it per project later.",
        button(
            p,
            "welcome-action",
            "Finish and add action",
            Variant::Ghost,
            None,
            true,
        )
        .on_press(|s: &mut App, tx: &mut Tx| {
            finish(s, tx);
            crate::plugin_host::commands::run(s, "terminal.add-global-action", None, tx);
        }),
    );
    let body = col()
        .w_full()
        .gap(10.0)
        .child(list(p, "welcome-options", rows))
        .child(super::remote::section(s, p))
        .child(list(p, "welcome-commands", vec![actions]));
    let card = widgets::dialog_card(p, DialogKind::Form).padding(20.0).gap(12.0)
        .child(text("Welcome to AI Coding").font(TextStyle::new(21.0, 600.0)).color(p.text))
        .child(text("Your OpenCode threads appear automatically. You can change these choices in Settings.").font(pages::BODY).color(p.muted).wrap())
        .child(scroller("welcome-scroll").build::<App>(p, col().w_full().grow(1.0).min_h(0.0), body))
        .child(row().w_full().child(spacer()).child(button(p, "welcome-done", "Get started", Variant::Contrast, None, true).on_press(finish)))
        .modal_tx(true, finish);
    widgets::sized_modal("welcome-modal", p, DialogSize::Large, Fit::Fixed, win, card)
}

pub(crate) fn mapped(dir: &str, root: &str) -> bool {
    imports::mapped(dir, root)
}
