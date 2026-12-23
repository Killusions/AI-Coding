use super::{SessionInfo, preferences};
use crate::{App, servers::runtime};

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn first_launch(s: &mut App, _: &mut rune::Tx) {
    use opencode_feature_session_menu::preferences::import_threads;
    use opencode_kit::client::SESSION_INDEX_PATH;
    const NS: &str = "opencode.settings";
    const KEY: &str = "initialThreadImport";
    if !s.persists() || s.window.is_settings() || !s.live() || s.fixture_run.stage.is_some() { return; }
    if !crate::storage::is_ready() {
        let deliver = s.deliverer();
        crate::storage::with_storage(move |_| deliver(Box::new(first_launch)));
        return;
    }
    let server = runtime::active(s).clone();
    let at = match crate::storage::json(NS, KEY) {
        None if s.window.fresh => *s.now_ms,
        Some(value) if value["server"] == server.as_str() => {
            let Some(at) = value["at"].as_i64() else { return };
            at
        }
        _ => return,
    };
    if at <= 0 { return; }
    crate::storage::set_json(NS, KEY, &serde_json::json!({ "server": server.as_str(), "at": at }));
    s.job_async(move |srv| async move {
        let mut rows = Vec::new();
        let mut path = SESSION_INDEX_PATH.to_owned();
        let cutoff = at - 3 * 86_400_000;
        loop {
            let page = match srv.get(&path).await {
                Ok(page) => page,
                Err(error) => return Box::new(move |s: &mut App, _: &mut rune::Tx| {
                    crate::status_toast::failed_wire(s, "Could not import threads", &error);
                }) as crate::jobs::Apply,
            };
            for item in page["data"].as_array().into_iter().flatten() {
                let info = opencode_kit::model::parse_session(item);
                if info.parent.is_some() || info.is_archived() || info.created <= 0 || info.created > at { continue; }
                let read = info.idle.get().filter(|&t| t <= at && info.unread()).unwrap_or_default();
                let settle = info.busy.get() <= info.idle.get() && info.active_ms().max(info.updated) < cutoff;
                if read > 0 || settle { rows.push((info.id.to_string(), read, settle)); }
            }
            let Some(next) = page["cursor"]["next"].as_str().filter(|c| !c.is_empty()) else { break };
            path = format!("/api/session?cursor={}&limit=500", crate::switcher::encode(next));
        }
        Box::new(move |s: &mut App, _: &mut rune::Tx| {
            if crate::storage::json(NS, KEY).is_some_and(|v| v["at"] == at && v["server"] == server.as_str()) {
                import_threads(s, &server, &rows);
                crate::storage::set_json(NS, KEY, &serde_json::Value::Bool(true));
            }
        }) as crate::jobs::Apply
    });
}

fn idle(s: &App, id: &str) -> bool {
    !s.family_busy(id) && !s.has_live_family(id) && s.family_queued(id) == 0
        && s.family_requests(id) == (None, None) && s.working_job(id).is_none()
}

pub(crate) fn eligible(s: &App, id: &str, closed: i64, inactive: bool) -> bool {
    let key = runtime::active(s);
    matches!(&*s.source, crate::Source::Live { server, .. } if server.is_local()) && s.can_write() && s.fixture_run.stage.is_none()
        && !crate::tabs::pins::state(s).doc.is_pinned_on(key, id)
        && s.session(id).is_some_and(|info| {
            let last_user = s.transcripts.get(id).and_then(|t| t.messages.iter().rev().find_map(|message| {
                if let opencode_kit::model::Message::User { id, .. } = message {
                    opencode_kit::model::user_created(id)
                } else { None }
            }));
            let last_run = info.busy.get().max(info.idle.get()).unwrap_or_default();
            let queued = last_user.is_some_and(|at| at > last_run && at.abs_diff(*s.now_ms) <= 120_000);
            !info.is_archived() && info.parent.is_none() && info.created > 0
                && (!inactive || info.updated.max(last_run) < closed)
                && !queued && closed >= info.created.max(last_user.or(info.busy.get()).unwrap_or_default())
        })
        && !preferences::kept_open(key, id) && !preferences::hidden(key, id) && preferences::hidden_until(key, id).is_none()
        && preferences::hidden_at(key, id).is_none() && idle(s, id)
}

pub(crate) fn settle(s: &mut App, id: &str) {
    let key = runtime::active(s).clone();
    preferences::update(s, preferences::Kind::KeepOpen, &key, id, false);
    preferences::update(s, preferences::Kind::Hidden, &key, id, true);
    if let Some(info) = s.session(id).cloned() {
        cleanup(s, &info, false);
    }
}

pub(super) fn cleanup(s: &mut App, info: &SessionInfo, deleted: bool) {
    let key = runtime::active(s).clone();
    if !matches!(&*s.source, crate::Source::Live { server, .. } if server.is_local()) || !s.can_write() || s.fixture_run.stage.is_some()
        || info.parent.is_some() || !idle(s, &info.id) { return; }
    let project = info.project.as_str();
    if project.is_empty() { return; }
    let directory = info.directory.as_str();
    if directory.is_empty() || !s.managed_worktrees(project).iter().any(|d| d == directory)
        || s.sessions.iter().any(|other| other.id != info.id && opencode_kit::path::contains(directory, &other.directory)) { return; }
    let (project, directory, id) = (project.to_owned(), directory.to_owned(), info.id.to_string());
    s.job_async(move |srv| async move {
        // The sidebar only contains a page of sessions. Confirm exclusive use with the server.
        let path = format!("/api/session?directory={}&limit=2", crate::switcher::encode(&directory));
        let exclusive = srv.get(&path).await.is_ok_and(|page| {
            page["cursor"]["next"].is_null() && page["data"].as_array().is_some_and(|rows| {
                if deleted { rows.is_empty() } else {
                    rows.len() == 1 && rows[0]["id"] == id && rows[0]["location"]["directory"] == directory
                }
            })
        });
        let removed = exclusive && clean_checkout(&directory)
            && srv.remove_worktree_force(&project, &directory, false).await.is_ok();
        Box::new(move |s: &mut App, _: &mut rune::Tx| {
            if removed { runtime::with_server(s, &key, |s| s.worktree_updated(&project)); }
        }) as crate::jobs::Apply
    });
}

#[cfg(not(target_arch = "wasm32"))]
fn clean_checkout(directory: &str) -> bool {
    let path = std::path::Path::new(directory);
    path.is_absolute() && path.join(".git").is_file() && path.canonicalize().is_ok_and(|p| p == path)
        && std::process::Command::new("git").current_dir(path)
            .args(["--no-optional-locks", "status", "--porcelain=v1", "--untracked-files=all", "--ignore-submodules=none"])
            .output().is_ok_and(|out| out.status.success() && out.stdout.is_empty() && out.stderr.is_empty())
}

#[cfg(target_arch = "wasm32")]
fn clean_checkout(_: &str) -> bool { false }
