use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Write};
use std::net::Shutdown;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::process::{ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, mpsc};
use std::time::Duration;

use opencode_kit::client_mcp::{McpCall, McpContent, McpResult, McpTool};
use serde_json::{Value, json};

use crate::App;

enum Access {
    Disabled,
    Enabled(HashMap<String, Worker>),
}

struct Worker {
    serial: u64,
    calls: mpsc::SyncSender<McpCall>,
    revoke: UnixStream,
}

impl Drop for Worker {
    fn drop(&mut self) {
        // Closing the proxy's input cancels even a pending native approval dialog.
        drop(self.revoke.shutdown(Shutdown::Both));
    }
}

static ACCESS: Mutex<Access> = Mutex::new(Access::Disabled);
static GENERATION: AtomicU64 = AtomicU64::new(0);
static NEXT_WORKER: AtomicU64 = AtomicU64::new(0);
static ENABLED: AtomicBool = AtomicBool::new(false);
static BUNDLE: LazyLock<Option<std::path::PathBuf>> = LazyLock::new(|| {
    let exe = std::env::current_exe().ok()?;
    let contents = exe.parent()?.parent()?;
    if !contents.join("Helpers/cua-driver").is_file()
        && !std::env::home_dir()?
            .join(".local/bin/cua-driver")
            .is_file()
    {
        return None;
    }
    [
        "Helpers/node",
        "Helpers/computer-use-approval",
        "Resources/computer-use.mjs",
    ]
    .iter()
    .all(|file| contents.join(file).is_file())
    .then(|| contents.to_owned())
});

pub(crate) fn generation() -> u64 {
    GENERATION.load(Ordering::Acquire)
}

pub(crate) fn check_startup(enabled: bool) {
    static STARTUP: std::sync::Once = std::sync::Once::new();
    STARTUP.call_once(|| {
        if !enabled {
            return;
        }
        std::thread::spawn(|| {
            if let Ok(exe) = std::env::current_exe()
                && let Some(contents) = exe.parent().and_then(|dir| dir.parent())
                && let Err(err) = Command::new(contents.join("Helpers/computer-use-approval")).arg("--startup").status()
            {
                eprintln!("Computer Use startup check failed: {err}");
            }
        });
    });
}

pub(crate) fn configure(enabled: bool) {
    let enabled = enabled && BUNDLE.is_some();
    if enabled == ENABLED.load(Ordering::Acquire) {
        return;
    }
    let mut state = ACCESS.lock().expect("computer use access lock");
    match (&*state, enabled) {
        (Access::Disabled, true) => *state = Access::Enabled(HashMap::new()),
        (Access::Enabled(_), false) => *state = Access::Disabled,
        _ => return,
    }
    ENABLED.store(enabled, Ordering::Release);
    GENERATION.fetch_add(1, Ordering::Release);
}

pub(super) fn tool() -> Option<McpTool> {
    ENABLED.load(Ordering::Acquire).then(|| McpTool::new("computer_use",
        "Control a local Mac app with per-thread approval. Use tools/list for action schemas. Supply a single pid in arguments except for list_apps and launch_app (bundle_id).",
        json!({"type":"object","properties":{"action":{"type":"string"},"arguments":{"type":"object"}},"required":["action"],"additionalProperties":false})))
}

pub(crate) fn revoke_thread(id: &str) {
    let mut state = ACCESS.lock().expect("computer use access lock");
    if let Access::Enabled(workers) = &mut *state {
        workers.remove(id);
    }
}

fn allowed(id: &str) -> bool {
    crate::plugin_host::stores::text("details", "plugin.details", "computerUseDisabled").is_none_or(|raw| {
        serde_json::from_str::<Vec<&str>>(&raw).is_ok_and(|disabled| !disabled.contains(&id))
    })
}

pub(super) fn dispatch(app: &App, call: McpCall) {
    let Some(sid) = call
        .session_id
        .as_deref()
        .filter(|id| !id.is_empty() && app.settings.computer_use && app.session(id).is_some() && allowed(id))
    else {
        call.respond(McpResult::error(
            "Computer use requires an enabled local thread",
        ));
        return;
    };
    let mut state = ACCESS.lock().expect("computer use access lock");
    let Access::Enabled(workers) = &mut *state else {
        call.respond(McpResult::error("Computer use unavailable"));
        return;
    };
    if !workers.contains_key(sid) {
        if workers.len() >= 8 {
            call.respond(McpResult::error("Too many active computer use threads"));
            return;
        }
        let (tx, rx) = mpsc::sync_channel(2);
        let Ok((input, peer)) = UnixStream::pair() else {
            call.respond(McpResult::error("Cannot open computer use channel"));
            return;
        };
        let Ok(revoke) = input.try_clone() else {
            call.respond(McpResult::error("Cannot register computer use channel"));
            return;
        };
        let id = sid.to_owned();
        let epoch = generation();
        let serial = NEXT_WORKER.fetch_add(1, Ordering::Relaxed);
        std::thread::spawn(move || {
            if let Ok(call) = rx.recv()
                && epoch == generation()
                && let Err(error) = serve(&id, call, &rx, epoch, input, peer)
            {
                eprintln!("Computer use: {error}");
            }
            let mut state = ACCESS.lock().expect("computer use access lock");
            if let Access::Enabled(workers) = &mut *state
                && generation() == epoch
                && workers.get(&id).is_some_and(|worker| worker.serial == serial)
            {
                workers.remove(&id);
            }
        });
        workers.insert(sid.to_owned(), Worker { serial, calls: tx, revoke });
    }
    if let Err(mpsc::TrySendError::Full(call) | mpsc::TrySendError::Disconnected(call)) =
        workers[sid].calls.try_send(call)
    {
        call.respond(McpResult::error("Computer use busy, retry shortly"));
    }
}

struct Bridge {
    input: UnixStream,
    output: BufReader<ChildStdout>,
}

impl Bridge {
    fn request(&mut self, id: u64, method: &str, params: Value) -> io::Result<Value> {
        writeln!(
            self.input,
            "{}",
            json!({"jsonrpc":"2.0", "id":id, "method":method, "params":params})
        )?;
        loop {
            let mut line = String::new();
            if self.output.read_line(&mut line)? == 0 {
                return Err(io::Error::other("Computer use driver exited"));
            }
            let mut message: Value = serde_json::from_str(&line)?;
            if message["id"] == id {
                if let Some(error) = message.get("error") {
                    return Err(io::Error::other(error.to_string()));
                }
                return Ok(message["result"].take());
            }
        }
    }

    fn invoke(&mut self, id: u64, args: &Value) -> io::Result<McpResult> {
        if args["action"] == "tools/list" {
            return self
                .request(id, "tools/list", json!({}))
                .map(McpResult::json);
        }
        let mut result = self.request(id, "tools/call", json!({"name":args["action"], "arguments":args.get("arguments").cloned().unwrap_or_else(|| json!({}))}))?;
        let mut content = Vec::new();
        for item in result["content"].as_array_mut().into_iter().flatten() {
            match item["type"].as_str() {
                Some("image") => content.push(McpContent::image(
                    serde_json::from_value::<String>(item["data"].take())?,
                    item["mimeType"].as_str().unwrap_or("image/png"),
                )),
                Some("text") => {
                    content.push(McpContent::text(item["text"].as_str().unwrap_or_default()))
                }
                _ => (),
            }
        }
        Ok(McpResult {
            content,
            is_error: result["isError"] == true,
        })
    }
}

fn serve(sid: &str, first: McpCall, rx: &mpsc::Receiver<McpCall>, epoch: u64, input: UnixStream, peer: UnixStream) -> io::Result<()> {
    let root = BUNDLE.as_ref().ok_or_else(|| io::Error::other("Missing computer use helpers"))?;
    let mut child = Command::new(root.join("Helpers/node"))
        .arg(root.join("Resources/computer-use.mjs"))
        .arg(sid)
        .env_remove("NODE_OPTIONS")
        .stdin(Stdio::from(OwnedFd::from(peer)))
        .stdout(Stdio::piped())
        .spawn()?;
    let mut bridge = Bridge {
        input,
        output: BufReader::new(child.stdout.take().expect("piped proxy output")),
    };
    let result = (|| {
        bridge.request(1, "initialize", json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"AI Coding","version":"1"}}))?;
        writeln!(
            bridge.input,
            "{}",
            json!({"jsonrpc":"2.0","method":"notifications/initialized"})
        )?;
        let mut call = first;
        for id in 2.. {
            if epoch != generation() {
                break;
            }
            let result = bridge.invoke(id, &call.arguments)?;
            call.respond(result);
            let Ok(next) = rx.recv_timeout(Duration::from_secs(600)) else {
                break;
            };
            call = next;
        }
        Ok(())
    })();
    drop(bridge.input.shutdown(Shutdown::Both));
    drop(bridge);
    child.wait()?;
    result
}
