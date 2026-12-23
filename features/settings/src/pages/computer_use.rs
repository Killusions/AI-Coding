use std::process::Command;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use opencode_ui::palette::Pal;
use rune::{El, row};

use crate::host::SettingsHost;

#[derive(Default)]
pub(crate) enum State {
    #[default]
    Unknown,
    Checking(Receiver<Status>),
    Checked(Status),
}

#[derive(Clone, Copy)]
pub(crate) enum Status {
    MissingBoth,
    MissingAccessibility,
    MissingScreen,
    Granted,
    Unavailable,
}

enum Event {
    Check(Receiver<Status>),
    Completed(Status),
}

fn step(state: &mut State, event: Event) {
    *state = match event {
        Event::Check(rx) => State::Checking(rx),
        Event::Completed(status) => State::Checked(status),
    };
}

fn permissions(mode: &str) -> Option<Status> {
    let exe = std::env::current_exe().ok()?;
    let helper = exe
        .parent()?
        .parent()?
        .join("Helpers/computer-use-approval");
    let result = Command::new(helper).arg(mode).output().ok()?;
    if !result.status.success() {
        return None;
    }
    match result.stdout.as_slice() {
        b"false false\n" => Some(Status::MissingBoth),
        b"false true\n" => Some(Status::MissingAccessibility),
        b"true false\n" => Some(Status::MissingScreen),
        b"true true\n" => Some(Status::Granted),
        _ => None,
    }
}

fn run(host: &mut dyn SettingsHost, mode: &'static str) {
    if matches!(host.settings_pages().computer_use, State::Checking(_)) {
        return;
    }
    let (tx, rx) = mpsc::channel();
    step(
        &mut host.settings_pages_mut().computer_use,
        Event::Check(rx),
    );
    let wake = host.waker();
    std::thread::spawn(move || {
        let status = permissions(mode).unwrap_or(Status::Unavailable);
        if tx.send(status).is_ok()
            && let Some(wake) = wake
        {
            wake();
        }
    });
}

pub fn refresh(host: &mut dyn SettingsHost) {
    run(host, "--status");
}

pub fn poll(host: &mut dyn SettingsHost) -> bool {
    let State::Checking(rx) = &host.settings_pages().computer_use else {
        return false;
    };
    let status = match rx.try_recv() {
        Ok(status) => status,
        Err(TryRecvError::Empty) => return false,
        Err(TryRecvError::Disconnected) => Status::Unavailable,
    };
    step(
        &mut host.settings_pages_mut().computer_use,
        Event::Completed(status),
    );
    true
}

pub(crate) fn controls<H: SettingsHost + 'static>(
    host: &H,
    p: &Pal,
    toggle: El,
    description: &str,
) -> (String, El) {
    let state = &host.settings_pages().computer_use;
    let guidance = match state {
        State::Unknown | State::Checking(_) => "Checking macOS permissions…",
        State::Checked(Status::MissingBoth) => {
            "Allow AI Coding (Beta) in Accessibility, then use Grant permissions again for Screen Recording."
        }
        State::Checked(Status::MissingAccessibility) => {
            "Screen Recording granted. Allow AI Coding (Beta) in Accessibility."
        }
        State::Checked(Status::MissingScreen) => {
            "Accessibility granted. Allow AI Coding (Beta) in Screen Recording, then restart the app."
        }
        State::Checked(Status::Granted) => "Accessibility and Screen Recording granted.",
        State::Checked(Status::Unavailable) => {
            "Could not check permissions. Open the installed AI Coding (Beta) app."
        }
    };
    let button = super::ghost_button::<H>(
        p,
        "computer-use-grant",
        "Grant permissions",
        None,
        false,
        matches!(
            state,
            State::Checked(
                Status::MissingBoth | Status::MissingAccessibility | Status::MissingScreen
            )
        ),
        |host, _| run(host, "--grant"),
    );
    (
        format!("{description} {guidance}"),
        row().center_y().gap(8.0).child(button).child(toggle),
    )
}
