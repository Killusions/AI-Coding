use opencode_ui::compact_comment::{compact_field_scroller, compact_input_field};
use rune::{El, Key, KeyEvent, TextEdit, TextStyle, Tx, col, el, row, text};
use session_view::composer::ComposerHost as _;
use session_view::dock::{Variant, button};
use session_view::palette::{Elevate as _, Pal};

use super::{App, BUFFER, Buffer, VIEW};

const FIELD: &str = "diff-comment-input";

#[derive(Default)]
pub(super) enum State {
    #[default]
    Closed,
    Writing {
        location: String,
        input: Box<TextEdit>,
    },
}

enum Event {
    Open(String),
    Add,
    Cancel,
}

enum Effect {
    Focus,
    Close(Option<String>),
}

fn step(state: &mut State, event: Event) -> Option<Effect> {
    match (event, &*state) {
        (Event::Open(location), State::Closed) => {
            *state = State::Writing {
                location,
                input: Box::default(),
            };
            Some(Effect::Focus)
        }
        (Event::Open(_), _) => Some(Effect::Focus),
        (Event::Add, State::Writing { location, input }) => {
            let message = input.text.trim();
            if message.is_empty() {
                return Some(Effect::Focus);
            }
            let comment = format!("{location}: {message}");
            *state = State::Closed;
            Some(Effect::Close(Some(comment)))
        }
        (Event::Cancel, State::Writing { .. }) => {
            *state = State::Closed;
            Some(Effect::Close(None))
        }
        _ => None,
    }
}

fn refresh(app: &mut App, tx: &mut Tx) {
    app.kernel
        .slots
        .get_mut(&BUFFER)
        .state
        .invalidate_highlights();
    crate::plugin_host::bump_scope(crate::plugin_host::SurfaceScope::Panels);
    tx.instant();
}

fn dispatch(app: &mut App, event: Event, tx: &mut Tx) {
    if matches!(event, Event::Add)
        && (!app.has_composer()
            || app.panel_session_id() != Some(app.kernel.slots.get(&BUFFER).session.as_str()))
    {
        return;
    }
    let Some(effect) = step(&mut app.kernel.slots.get_mut(&BUFFER).comment, event) else {
        return;
    };
    refresh(app, tx);
    match effect {
        Effect::Focus => {
            app.composer.focused = false;
            if let State::Writing { input, .. } = &mut app.kernel.slots.get_mut(&BUFFER).comment {
                input.focused = true;
            }
            tx.focus_when_shown(FIELD, false);
        }
        Effect::Close(comment) => {
            app.kernel.slots.get_mut(&BUFFER).state.set_selection(None);
            if let Some(mut comment) = comment {
                let len = app.composer.text.len();
                if len > 0 && !app.composer.text.ends_with('\n') {
                    comment.insert(0, '\n');
                }
                app.composer.set_caret(len);
                app.composer.insert(&comment);
                app.composer.mark_edited();
                app.composer_on_change(tx);
            }
            tx.focus_when_shown(VIEW, false);
        }
    }
}

pub(super) fn open(app: &mut App, location: String, tx: &mut Tx) {
    dispatch(app, Event::Open(location), tx);
}

pub(super) fn key(app: &mut App, ev: &KeyEvent, tx: &mut Tx) -> Option<bool> {
    if matches!(app.kernel.slots.get(&BUFFER).comment, State::Closed) {
        return None;
    }
    match ev.key {
        Key::Escape => dispatch(app, Event::Cancel, tx),
        Key::Enter if !ev.mods.shift => dispatch(app, Event::Add, tx),
        _ => return Some(false),
    }
    Some(true)
}

pub(super) fn overlay(buffer: &Buffer, p: &Pal) -> Option<El> {
    let State::Writing { location, input } = &buffer.comment else {
        return None;
    };
    let field = compact_input_field(
        input,
        TextStyle::new(14.0, 440.0).lh(20.0),
        FIELD,
        "Diff comment",
        "Write a comment…",
        44.0,
        true,
        p,
    )
    .autofocus()
    .return_inserts_newline(true)
    .on_edit_opt(rune::edit_access_opt(|app: &mut App| {
        match &mut app.kernel.slots.get_mut(&BUFFER).comment {
            State::Writing { input, .. } => Some(input.as_mut()),
            State::Closed => None,
        }
    }))
    .on_input_change(refresh);
    let cancel = button(
        p,
        "diff-comment-cancel",
        "Cancel",
        Variant::Ghost,
        None,
        true,
    )
    .on_press(|app: &mut App, tx: &mut Tx| dispatch(app, Event::Cancel, tx));
    let add = button(
        p,
        "diff-comment-add",
        "Add to prompt",
        Variant::Contrast,
        None,
        !input.text.trim().is_empty(),
    )
    .on_press(|app: &mut App, tx: &mut Tx| dispatch(app, Event::Add, tx));
    let card = col()
        .key("diff-comment-editor")
        .w_full()
        .max_w(420.0)
        .padding(12.0)
        .gap(10.0)
        .radius(10.0)
        .fill(p.layer1)
        .elevate(p.floating)
        .child(
            text(location.clone())
                .font(TextStyle::new(12.0, 500.0).mono())
                .color(p.muted)
                .truncate(),
        )
        .child(compact_field_scroller::<App>(
            p,
            "diff-comment-scroll",
            44.0,
            true,
            field,
        ))
        .child(
            row()
                .w_full()
                .center_y()
                .gap(6.0)
                .child(el().grow(1.0))
                .child(cancel)
                .child(add),
        );
    Some(
        col()
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .center()
            .padding(10.0)
            .raise()
            .on_background_press(|_: &mut App| {})
            .child(card),
    )
}
