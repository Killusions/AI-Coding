use super::{App, Incoming, Place, Route, Tracked, Tx};
use crate::pickers::PickerHost as _;
use crate::servers::runtime;
use opencode_kernel::Slot;

#[derive(Default)]
enum State {
    #[default]
    Idle,
    Creating,
}

enum Event {
    Open,
    Finished,
}

fn step(state: &mut State, event: Event) -> bool {
    match (&*state, event) {
        (State::Idle, Event::Open) => {
            *state = State::Creating;
            true
        }
        (_, Event::Finished) => {
            *state = State::Idle;
            false
        }
        _ => false,
    }
}

static START: Slot<State> = Slot::new_untracked_mut();

impl App {
    pub(crate) fn start_draft_tool(&mut self, draft: String, tool: String, action: String) {
        if !matches!(tool.as_str(), "terminal" | "action" | "review.open" | "file.browse" | "file.search")
            || !matches!(&*self.route, Route::Draft(id) if id == &draft)
            || !self.live()
            || !self.can_write()
            || self.draft_dir().is_empty()
            || !step(self.kernel.slots.get_or_default(&START), Event::Open)
        {
            return;
        }
        let server = runtime::active(self).clone();
        let route = Tracked::version(&self.route);
        let folder = self.draft_dir().to_owned();
        let base = self.draft_base().map(str::to_owned);
        let creates = self.draft_creates();
        let place = self.start_place();
        let selection = self.selection();
        self.job_async(move |srv| async move {
            let result = async {
                let directory = match place {
                    Place::Existing(dir) => dir,
                    Place::New {
                        project,
                        from,
                        branch,
                    } => {
                        srv.create_worktree(&project, &from, branch.as_deref())
                            .await?
                    }
                };
                srv.create_session_as(
                    &opencode_kit::client::session_id(),
                    &directory,
                    (!selection.agent.is_empty()).then_some(selection.agent.as_str()),
                    (!selection.model.id.is_empty()).then_some(&selection.model),
                )
                .await
            }
            .await;
            Box::new(move |s: &mut App, tx: &mut Tx| {
                step(s.kernel.slots.get_mut(&START), Event::Finished);
                if route != Tracked::version(&s.route)
                    || runtime::active(s) != &server
                    || s.draft_dir() != folder
                    || s.draft_creates() != creates
                    || s.draft_base() != base.as_deref()
                {
                    return;
                }
                let info = match result {
                    Ok(info) => info,
                    Err(error) => {
                        return crate::status_toast::failed_wire(
                            s,
                            "Could not start thread",
                            &error,
                        );
                    }
                };
                let id = info.id.to_string();
                let key = s.terminal_workspace_key_for_session(&id);
                s.kernel
                    .slots
                    .get_mut(&crate::terminal::TERMINAL)
                    .prepare_new_thread(key, &info.directory);
                crate::incoming::reply(s, Incoming::Created(info, None), tx);
                if s.active_session_id() != Some(&id) {
                    return;
                }
                if tool == "terminal" {
                    s.toggle_terminal(tx);
                } else if tool == "action" {
                    let input = serde_json::json!({ "session": id, "action": action });
                    crate::plugin_host::commands::run(
                        s,
                        "terminal.draft-action",
                        Some(&input.to_string()),
                        tx,
                    );
                } else {
                    crate::plugin_host::commands::run(s, &tool, None, tx);
                }
            }) as crate::jobs::Apply
        });
    }
}
