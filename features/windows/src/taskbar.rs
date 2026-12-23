//! What a window's taskbar button says about the sessions in its tabs (`rune::Taskbar`): one
//! machine per window, stepped by each poll from the marks its tabs already show
//! (`session_status`), so it costs nothing while nothing changes and a window that never runs
//! anything never touches the taskbar. Each window speaks for its own tabs: with several
//! windows, the button that lights is the one with the session that needs you.
//!
//! The rules:
//! - **Bar:** amber while a session waits on you (a permission or a question); else red while a
//!   run failed and you haven't looked at it; else Windows' moving bar while a session works;
//!   else none.
//! - **Badge:** new requests and finished runs since the app was last in front.
//! - **Flash:** only for a new permission or question while the app isn't in front and no
//!   toast announced it (Settings turned that kind's notifications off, or the system has
//!   none): twice, then the button stays lit until the window comes forward. Never for a run
//!   that ends, never during Focus Assist (Rune), and it stops when the request is answered
//!   anywhere.

#![cfg(not(target_arch = "wasm32"))]
#![forbid(unsafe_code)]

use rune::TaskbarProgress;

/// What the window's tabs need.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    /// Tabs whose session waits on a permission or a question.
    pub waiting: u32,
    /// Tabs whose run ended since they were last looked at.
    pub unread: u32,
    /// One of those ended failed.
    pub failed: bool,
    /// A tab's session works.
    pub busy: bool,
    /// Additional badge count set by plugins (`App:SetBadge`), added onto host waiting/unread.
    pub plugin_badge: u32,
}

impl Summary {
    fn progress(self) -> TaskbarProgress {
        if self.waiting > 0 {
            return TaskbarProgress::Paused;
        }
        if self.failed {
            return TaskbarProgress::Error;
        }
        if self.busy {
            return TaskbarProgress::Busy;
        }
        TaskbarProgress::None
    }

    fn shown(self, n: u32) -> rune::Taskbar {
        // Official's `notification.taskbar.badge` (`desktop-app.tsx:301`), in the app's language.
        let description = opencode_i18n::plural!("notification.taskbar.badge", n);
        rune::Taskbar::new().progress(self.progress()).badge(n, description)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Acknowledged {
    waiting: u32,
    unread: u32,
    plugin: u32,
}

impl Acknowledged {
    fn update(self, summary: Summary, focused: bool) -> Self {
        let remaining = |seen: u32, current: u32| if focused { current } else { seen.min(current) };
        Self {
            waiting: remaining(self.waiting, summary.waiting),
            unread: remaining(self.unread, summary.unread),
            plugin: remaining(self.plugin, summary.plugin_badge),
        }
    }

    fn badge(self, summary: Summary) -> u32 {
        (summary.waiting - self.waiting)
            .saturating_add(summary.unread - self.unread)
            .saturating_add(summary.plugin_badge - self.plugin)
    }
}

/// A window's taskbar button.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Taskbar {
    /// Shows nothing, and never showed anything: the taskbar's COM object isn't made.
    #[default]
    Blank,
    /// Shows `summary`; `lit` while a flash for one of its requests stays on the button.
    Showing { summary: Summary, acknowledged: Acknowledged, lit: bool },
}

#[derive(Clone, Copy, Debug)]
pub enum Event {
    /// A poll read the tabs. `focused`: one of the app's windows is in front. `announced`: a toast tells of a
    /// new permission or question (Settings has both on and the system shows notifications).
    Polled { summary: Summary, focused: bool, announced: bool },
    /// The window came to the front: Windows put out the button's light itself.
    Focused,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    Show(rune::Taskbar),
    Flash(bool),
}

impl Taskbar {
    pub fn step(self, event: Event) -> (Taskbar, Vec<Effect>) {
        match (self, event) {
            (Taskbar::Blank, Event::Polled { summary, .. }) if summary == Summary::default() => (Taskbar::Blank, Vec::new()),
            (Taskbar::Blank, Event::Focused) => (Taskbar::Blank, Vec::new()),
            (Taskbar::Showing { summary, acknowledged, lit }, Event::Focused) => {
                let mut effects = Vec::new();
                if acknowledged.badge(summary) > 0 {
                    effects.push(Effect::Show(summary.shown(0)));
                }
                if lit {
                    effects.push(Effect::Flash(false));
                }
                (Taskbar::Showing { summary, acknowledged: acknowledged.update(summary, true), lit: false }, effects)
            }
            (state, Event::Polled { summary, focused, announced }) => {
                let (before, seen, lit) = match state {
                    Taskbar::Blank => (Summary::default(), Acknowledged::default(), false),
                    Taskbar::Showing { summary, acknowledged, lit } => (summary, acknowledged, lit),
                };
                let mut effects = Vec::new();
                let acknowledged = seen.update(summary, focused);
                let badge = acknowledged.badge(summary);
                if (before.progress(), seen.badge(before)) != (summary.progress(), badge) {
                    effects.push(Effect::Show(summary.shown(badge)));
                }
                let asked = summary.waiting > before.waiting && !focused && !announced;
                let lit = match (lit, asked, summary.waiting) {
                    (_, true, _) => {
                        effects.push(Effect::Flash(true));
                        true
                    }
                    (true, false, 0) => {
                        effects.push(Effect::Flash(false));
                        false
                    }
                    (lit, false, _) => lit,
                };
                (Taskbar::Showing { summary, acknowledged, lit }, effects)
            }
        }
    }
}
