use std::path::Path;
use std::process::Command;
use std::sync::{OnceLock, RwLock};

use super::{NS, TREES, Trees};
use serde_json::Value;

static LINKS: OnceLock<RwLock<Trees>> = OnceLock::new();

fn links() -> &'static RwLock<Trees> {
    LINKS.get_or_init(|| {
        RwLock::new(
            crate::storage::json(NS, TREES)
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or_default(),
        )
    })
}

pub(super) fn merge(trees: Trees) {
    let mut saved = links().write().unwrap_or_else(|e| e.into_inner());
    for (tree, root) in trees {
        saved.entry(tree).or_insert(root);
    }
    let value = serde_json::json!(&*saved);
    drop(saved);
    crate::storage::set_json(NS, TREES, &value);
}

pub(super) fn mapped(dir: &str, root: &str) -> bool {
    crate::storage::is_ready()
        && links()
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(dir)
            .is_some_and(|v| v == root)
}

fn link(trees: &mut Trees, dir: &Path) {
    let Ok(tree) = dir.canonicalize() else { return };
    let Ok(pointer) = std::fs::read_to_string(tree.join(".git")) else {
        return;
    };
    let Some(admin) = pointer.trim().strip_prefix("gitdir: ") else {
        return;
    };
    let Ok(admin) = tree.join(admin).canonicalize() else {
        return;
    };
    let Some(common) = admin
        .parent()
        .filter(|p| p.ends_with("worktrees"))
        .and_then(Path::parent)
    else {
        return;
    };
    if common.ends_with(".git")
        && let Some(root) = common.parent()
        && let Ok(back) = std::fs::read_to_string(admin.join("gitdir"))
        && admin.join(back.trim()).canonicalize().ok().as_ref() == Some(&tree.join(".git"))
    {
        trees.insert(
            tree.to_string_lossy().into_owned(),
            root.to_string_lossy().into_owned(),
        );
    }
}

pub(super) fn discover() -> Vec<(&'static str, Trees)> {
    let Some(home) = std::env::home_dir() else {
        return vec![];
    };
    let installed = |name: &str| {
        [home.join("Applications"), "/Applications".into()]
            .iter()
            .any(|dir| dir.join(name).is_dir())
    };
    let mut sources = Vec::new();
    let mut chamber = Trees::new();
    if installed("OpenChamber.app")
        && let Ok(bytes) = std::fs::read(home.join(".config/openchamber/settings.json"))
        && let Ok(settings) = serde_json::from_slice::<Value>(&bytes)
        && let Some(projects) = settings["projects"].as_array()
    {
        for project in projects.iter().filter(|p| !p["lastOpenedAt"].is_null()) {
            let Some(path) = project["path"].as_str().map(Path::new) else {
                continue;
            };
            link(&mut chamber, path);
            if let Ok(entries) = std::fs::read_dir(path.join(".git/worktrees")) {
                for entry in entries.flatten() {
                    if let Ok(file) = std::fs::read_to_string(entry.path().join("gitdir"))
                        && let Some(tree) = Path::new(file.trim()).parent()
                    {
                        link(&mut chamber, tree);
                    }
                }
            }
        }
    }
    if !chamber.is_empty() {
        sources.push(("OpenChamber", chamber));
    }
    let mut t3 = Trees::new();
    if installed("T3 Code.app") || installed("AI Coding.app") {
        for (db, query) in [
            (
                "statev2.sqlite",
                "SELECT DISTINCT json_extract(payload_json,'$.worktreePath') AS path FROM orchestration_v2_projection_threads WHERE default_provider='opencode' AND deleted_at IS NULL",
            ),
            (
                "state.sqlite",
                "SELECT DISTINCT worktree_path AS path FROM projection_threads JOIN projection_thread_sessions USING(thread_id) WHERE provider_name='opencode' AND deleted_at IS NULL",
            ),
        ] {
            let path = home.join(".t3/userdata").join(db);
            if !path.is_file() {
                continue;
            }
            let read = |file: &Path| {
                Command::new("/usr/bin/sqlite3")
                    .args(["-init", "/dev/null", "-readonly", "-json"])
                    .arg(file)
                    .arg(query)
                    .output()
                    .ok()
                    .filter(|result| result.status.success())
            };
            // A closed WAL database without its sidecars can fail to open read-only on macOS.
            let result = read(&path).or_else(|| {
                if ["-wal", "-shm", "-journal"].iter().any(|suffix| {
                    path.with_file_name(format!("{db}{suffix}"))
                        .try_exists()
                        .unwrap_or(true)
                }) {
                    return None;
                }
                let file = path
                    .to_str()?
                    .replace('%', "%25")
                    .replace('?', "%3F")
                    .replace('#', "%23");
                read(Path::new(&format!("file:{file}?immutable=1")))
            });
            if let Some(result) = result
                && let Ok(rows) = serde_json::from_slice::<Vec<Value>>(&result.stdout)
            {
                for path in rows.iter().filter_map(|r| r["path"].as_str()) {
                    link(&mut t3, Path::new(path));
                }
            }
        }
    }
    if !t3.is_empty() {
        sources.push(("T3 Code", t3));
    }
    sources
}
