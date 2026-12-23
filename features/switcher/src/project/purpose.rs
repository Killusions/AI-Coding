use super::{ProjectSwitcher, ProjectSwitcherHost, RowKind, Tx, close, open_with_focus};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Purpose {
    #[default]
    NewSession,
    Terminal,
    /// One project's worktrees alone, omitting a folder such as a session's missing one.
    Worktree {
        omit: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorktreePick {
    Create,
    Directory(String),
}

impl ProjectSwitcher {
    pub(super) fn terminal(&self) -> bool {
        self.state
            .open_state()
            .is_some_and(|open| open.purpose == Purpose::Terminal)
    }
}

pub fn open_terminal(host: &mut dyn ProjectSwitcherHost, tx: &mut Tx) {
    open_with_focus(host, tx.focused().map(str::to_owned));
    if let Some(open) = host.project_switcher_mut().state.open_state_mut() {
        open.purpose = Purpose::Terminal;
    }
    tx.instant();
}

pub(super) fn choose_terminal(host: &mut dyn ProjectSwitcherHost, row: RowKind, tx: &mut Tx) {
    let (server, directory) = match row {
        RowKind::NoProject => (None, None),
        RowKind::Project {
            server, directory, ..
        }
        | RowKind::Worktree {
            server, directory, ..
        } => (server, Some(directory)),
        _ => return,
    };
    close(host, false);
    host.start_terminal(server, directory, tx);
    tx.instant();
}
