use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::{
    Mutex, Once,
    atomic::{AtomicU64, Ordering},
};

use opencode_feature_settings::{list, pages, setting};
use opencode_kernel::{AppEnv, Slot};
use rune::{Color, El, col, icon, row};
use serde_json::Value;
use session_view::palette::Pal;

use crate::App;

enum State {
    Off,
    Starting(Child),
    Running(Child, Value),
    Failed,
}

enum Event {
    Started(Child),
    Status(u32, Value),
    Exited(u32),
    Failure,
    Stop,
}

static HOST: Mutex<State> = Mutex::new(State::Off);
static VERSION: AtomicU64 = AtomicU64::new(1);
pub(super) static SEEN: Slot<u64> = Slot::new();
static RESTORE: Once = Once::new();

fn step(state: &mut State, event: Event) -> Option<Child> {
    let old = std::mem::replace(state, State::Off);
    let mut stop = None;
    *state = match (old, event) {
        (State::Off | State::Failed, Event::Started(child)) => State::Starting(child),
        (State::Starting(c) | State::Running(c, _), Event::Status(pid, status))
            if c.id() == pid =>
        {
            State::Running(c, status)
        }
        (State::Starting(c) | State::Running(c, _), Event::Exited(pid)) if c.id() == pid => {
            stop = Some(c);
            State::Failed
        }
        (State::Starting(c) | State::Running(c, _), e @ (Event::Stop | Event::Failure)) => {
            stop = Some(c);
            if matches!(e, Event::Stop) {
                State::Off
            } else {
                State::Failed
            }
        }
        (_, Event::Failure) => State::Failed,
        (_, Event::Stop) => State::Off,
        (current, Event::Started(c)) => {
            stop = Some(c);
            current
        }
        (current, _) => current,
    };
    stop
}

fn update(event: Event) {
    let stop = {
        let mut state = HOST.lock().unwrap();
        step(&mut state, event)
    };
    if let Some(mut child) = stop {
        let _ = child.kill();
        let _ = child.wait();
    }
    VERSION.fetch_add(1, Ordering::Release);
}

fn start(s: &App, pair: bool) -> std::io::Result<()> {
    let data = crate::dirs::data().ok_or(std::io::ErrorKind::NotFound)?;
    let path = data.join("phone-access.json");
    if !pair && (!path.is_file() || !matches!(*HOST.lock().unwrap(), State::Off)) {
        return Ok(());
    }
    std::fs::create_dir_all(data)?;
    let exe = std::env::current_exe()?;
    let contents = exe.ancestors().nth(2).ok_or(std::io::ErrorKind::NotFound)?;
    let mut child = Command::new(contents.join("Helpers/node"))
        .arg("--use-system-ca")
        .arg(contents.join("Resources/remote/host.mjs"))
        .arg(path)
        .arg(
            crate::servers::sidecar::registration_file_cached()
                .ok_or(std::io::ErrorKind::NotFound)?,
        )
        .env_remove("NODE_OPTIONS")
        .env_remove("NODE_PATH")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let pid = child.id();
    let out = child.stdout.take().unwrap();
    let wake = s.waker();
    update(Event::Started(child));
    std::thread::spawn(move || {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if let Ok(status) = serde_json::from_str(&line) {
                update(Event::Status(pid, status));
                if let Some(wake) = &wake {
                    wake();
                }
            }
        }
        update(Event::Exited(pid));
        if let Some(wake) = wake {
            wake();
        }
    });
    Ok(())
}

fn send(s: &App, command: &str) {
    let off = matches!(*HOST.lock().unwrap(), State::Off | State::Failed);
    if off && command == "pair" && start(s, true).is_err() {
        update(Event::Failure);
        return;
    }
    let mut state = HOST.lock().unwrap();
    if let State::Starting(c) | State::Running(c, _) = &mut *state
        && writeln!(c.stdin.as_mut().unwrap(), "{command}").is_err()
    {
        drop(state);
        update(Event::Failure);
    }
}

pub(super) fn poll(s: &mut App) -> bool {
    if s.persists() {
        RESTORE.call_once(|| {
            if start(s, false).is_err() {
                update(Event::Failure);
            }
        });
    }
    if !s.settings_open() && !super::welcome::visible(s) {
        return false;
    }
    let version = VERSION.load(Ordering::Acquire);
    if *s.kernel.slots.untracked(&SEEN) == version {
        return false;
    }
    *s.kernel.slots.get_mut(&SEEN) = version;
    true
}

pub(super) fn section(s: &App, p: &Pal) -> El {
    let _ = s.kernel.slots.get(&SEEN);
    let (label, status) = {
        let state = HOST.lock().unwrap();
        match &*state {
            State::Off => ("Off", Value::Null),
            State::Failed => ("Unavailable. Retry from the installed app", Value::Null),
            State::Starting(_) => ("Starting", Value::Null),
            State::Running(_, v) => (
                match v["connection"].as_str() {
                    Some("connected") => "Connected",
                    Some("reconnecting") => "Reconnecting",
                    _ => "Connecting",
                },
                v.clone(),
            ),
        }
    };
    let link = status["link"].as_str();
    let devices = status["devices"].as_array().map_or(&[][..], Vec::as_slice);
    let mut controls = row().center_y().gap(8.0);
    let welcome = super::welcome::visible(s);
    if !welcome && label != "Off" {
        controls = controls.child(pages::ghost_button::<App>(
            p,
            "phone-stop",
            "Turn off",
            None,
            false,
            true,
            |_, _| {
                update(Event::Stop);
                if let Some(data) = crate::dirs::data() {
                    if let Err(error) = std::fs::remove_file(data.join("phone-access.json"))
                        && error.kind() != std::io::ErrorKind::NotFound
                    {
                        update(Event::Failure);
                    }
                }
            },
        ));
    }
    let action = if link.is_some() {
        "Cancel"
    } else {
        "Pair phone"
    };
    controls = controls.child(
        row()
            .key("phone-pair")
            .role("button")
            .label(action)
            .px(10.0)
            .h(28.0)
            .center_y()
            .radius(6.0)
            .fill(p.layer2)
            .hover(p.hover)
            .child(rune::text(action).font(pages::NAME).color(p.text))
            .on_press(move |s: &mut App| {
                send(s, if action == "Cancel" { "cancel" } else { "pair" })
            }),
    );
    let mut rows = vec![setting(
        p,
        "phone-access",
        &format!("OpenChamber Mobile · {label}"),
        if welcome {
            "Scan the QR code in OpenChamber. Paired phones can read threads, send prompts and approve actions."
        } else {
            "In OpenChamber, tap Scan QR code. Paired phones can read threads, send prompts and approve actions. Turning off removes all devices."
        },
        controls,
    )];
    if let Some(qr) = link.and_then(opencode_plugin_runtime::qr::encode) {
        let glyph = opencode_plugin_runtime::icons::resolve("", &qr.icon);
        rows.push(
            col()
                .w_full()
                .gap(10.0)
                .child(
                    rune::text(
                        "Scan in OpenChamber within 2 minutes. Only scan on your own phone.",
                    )
                    .font(pages::BODY)
                    .color(p.text)
                    .wrap(),
                )
                .child(
                    row()
                        .fill(Color::WHITE)
                        .w(300.0)
                        .h(300.0)
                        .child(icon(glyph, 300.0).color(Color::BLACK)),
                ),
        );
    }
    for device in devices.iter().filter(|_| !welcome) {
        let Some(id) = device["id"].as_str() else {
            continue;
        };
        let command = format!("revoke:{id}");
        let button = row()
            .key(format!("phone-revoke-{id}"))
            .role("button")
            .label("Revoke")
            .px(10.0)
            .h(28.0)
            .center_y()
            .radius(6.0)
            .hover(p.hover)
            .child(rune::text("Revoke").font(pages::NAME).color(p.text))
            .on_press(move |s: &mut App| send(s, &command));
        rows.push(setting(
            p,
            &format!("phone-{id}"),
            device["name"].as_str().unwrap_or("Phone"),
            "Paired device",
            button,
        ));
    }
    pages::section(
        p,
        "settings-remote",
        Some("OpenChamber · Private Relay"),
        list(p, "phone-devices", rows),
    )
}
