use crate::{
    App, Route, Source,
    palette::Pal,
    popup::{self, Item, Menu},
    servers::runtime,
    status_toast,
};
use opencode_ui::style::UI_SMALL;
use rune::{El, Tx, icon, row, text};
use rune_theme_opencode::icons as ic;
use std::time::Duration;

pub(super) fn label<'a>(s: &'a App, dir: &str) -> Option<&'a str> {
    let server = runtime::active(s);
    let branches = &s.sidebar_inbox.branches;
    branches
        .get(server, dir)
        .or_else(|| branches.is_detached(server, dir).then_some("Detached HEAD"))
}

pub(super) fn button(p: &Pal, dir: &str, branch: &str, linked: bool, compact: bool) -> El {
    let directory = dir.to_owned();
    let help = format!("{branch}\n{dir}\nBranches and worktrees");
    row()
        .key("thread-branch")
        .role("button")
        .label(help.clone())
        .help(help)
        .h(26.0)
        .max_w(if compact { 112.0 } else { 184.0 })
        .px(6.0)
        .gap(4.0)
        .center_y()
        .radius(6.0)
        .fill(p.layer2)
        .hover(p.hover)
        .press(p.pressed)
        .child(
            icon(
                if linked {
                    &ic::OUTLINE_WORKTREE
                } else {
                    &ic::BRANCH
                },
                14.0,
            )
            .color(p.icon_muted),
        )
        .child(
            text(branch.to_owned())
                .font(UI_SMALL)
                .color(p.text)
                .shrink()
                .min_w(0.0)
                .truncate(),
        )
        .child(icon(&ic::CHEVRON_DOWN, 12.0).color(p.icon_muted))
        .on_press(move |s: &mut App, tx: &mut Tx| open(s, &directory, "thread-branch", tx))
}

fn git(dir: &str, args: &[&str]) -> Result<String, String> {
    let out = std::process::Command::new("git")
        .current_dir(dir)
        .arg("--no-optional-locks")
        .args(args)
        .output()
        .map_err(|err| err.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_owned());
    }
    String::from_utf8(out.stdout).map_err(|e| e.to_string())
}

struct Choices {
    root: String,
    current: String,
    trees: Vec<(String, String)>,
    branches: Vec<String>,
}

impl Choices {
    fn read(dir: &str) -> Result<Self, String> {
        let current = git(dir, &["rev-parse", "--show-toplevel"])?
            .trim_end_matches('\n')
            .to_owned();
        let raw = git(dir, &["worktree", "list", "--porcelain", "-z"])?;
        let mut trees = Vec::new();
        for record in raw.split("\0\0") {
            let mut fields = record.split('\0');
            let Some(path) = fields.next().and_then(|f| f.strip_prefix("worktree ")) else {
                continue;
            };
            if fields
                .clone()
                .any(|f| f.starts_with("prunable") || f == "bare")
            {
                continue;
            }
            let branch = fields
                .find_map(|f| f.strip_prefix("branch refs/heads/"))
                .unwrap_or("Detached HEAD");
            trees.push((path.to_owned(), branch.to_owned()));
        }
        let root = trees.first().ok_or("No working tree found")?.0.clone();
        let branches = git(
            dir,
            &[
                "for-each-ref",
                "--sort=-committerdate",
                "--format=%(refname:strip=2)",
                "refs/heads",
                "refs/remotes/origin",
            ],
        )?
        .lines()
        .filter(|b| *b != "origin/HEAD")
        .map(str::to_owned)
        .collect();
        Ok(Self {
            root,
            current,
            trees,
            branches,
        })
    }

    fn menu(&self, query: &str, writable: bool) -> Menu {
        let q = query.trim().to_lowercase();
        let matches = |s: &str| s.to_lowercase().contains(&q);
        let mut menu = Menu::new("Branches and worktrees")
            .width(352.0)
            .group("Worktrees");
        menu = menu.item(
            Item::new("move-new", "New worktree…")
                .icon(&ic::PLUS)
                .enabled(writable),
        );
        for (i, (path, branch)) in self
            .trees
            .iter()
            .enumerate()
            .filter(|(_, (d, b))| matches(d) || matches(b))
            .take(24)
        {
            let name = if i == 0 {
                "Local"
            } else {
                opencode_kit::path::basename(path)
            };
            menu = menu.item(
                Item::new(format!("move-to:{path}"), format!("{name} · {branch}"))
                    .icon(if i == 0 {
                        &ic::MONITOR
                    } else {
                        &ic::OUTLINE_WORKTREE
                    })
                    .checked(*path == self.current)
                    .enabled(writable && *path != self.current),
            );
        }
        let mut bases = Menu::new("New worktree from");
        let mut switches = Vec::new();
        for b in self.branches.iter().filter(|b| matches(b)).take(60) {
            bases = bases.item(
                Item::new(format!("move-new:{b}"), b.clone())
                    .icon(&ic::BRANCH)
                    .enabled(writable),
            );
            if !self.trees.iter().any(|(_, name)| name == b) {
                switches.push(
                    Item::new(format!("switch:{b}"), b.clone())
                        .icon(&ic::BRANCH)
                        .enabled(writable),
                );
            }
        }
        menu = menu
            .submenu_icon("from", "New worktree from…", &ic::BRANCH_OUT, bases)
            .group("Switch branch");
        if !q.is_empty() && !self.branches.iter().any(|b| b == query.trim()) {
            menu = menu.item(
                Item::new(
                    format!("create:{}", query.trim()),
                    format!("Create branch {}", query.trim()),
                )
                .icon(&ic::PLUS)
                .enabled(writable),
            );
        }
        menu.items(switches)
    }
}

fn writable(s: &App, dir: &str) -> bool {
    s.can_write()
        && !s
            .sessions
            .iter()
            .any(|i| i.directory.as_str() == dir && (s.busy(&i.id) || s.family_queued(&i.id) > 0))
}

pub(crate) fn open(s: &mut App, dir: &str, anchor: &'static str, tx: &mut Tx) {
    if s.popup.open_at(anchor) {
        return popup::dismiss(s, tx);
    }
    if !matches!(&*s.source, Source::Live { server, .. } if server.is_local()) {
        if let Some(project) = s
            .draft_project()
            .map(|p| p.id.clone())
            .filter(|_| matches!(*s.route, Route::Draft(_)))
        {
            s.open_project_worktrees(&project, tx);
        } else {
            super::location_card::open_card(s, tx);
        }
        return;
    }
    let dir = dir.to_owned();
    let route = (*s.route).clone();
    let server = runtime::active(s).clone();
    s.job_after(Duration::ZERO, move |_| {
        let options = Choices::read(&dir);
        Box::new(move |s, tx| {
            if *s.route != route || runtime::active(s) != &server {
                return;
            }
            let choices = match options {
                Ok(c) => c,
                Err(e) => return status_toast::fail(s, "Could not load branches", e),
            };
            let root = choices.root.clone();
            let enabled = writable(s, &dir);
            popup::open_searchable(
                s,
                "Search branches and worktrees",
                move |_, q| choices.menu(q, enabled),
                anchor,
                tx,
                move |s: &mut App, pick, _| {
                    let Some(pick) = pick else { return };
                    if *s.route != route || runtime::active(s) != &server || !writable(s, &dir) {
                        return;
                    }
                    if pick.starts_with("move-") {
                        match &*s.route {
                            Route::Draft(_) => {
                                let Some(id) = s.draft_project().map(|p| p.id.clone()) else {
                                    return;
                                };
                                if let Some(path) = pick.strip_prefix("move-to:") {
                                    if path != root {
                                        s.note_existing_worktree(&id, path.into());
                                    }
                                    s.set_draft_dir(path.into());
                                } else {
                                    s.choose_new_worktree(&id, root);
                                    if let Some(base) = pick.strip_prefix("move-new:") {
                                        s.set_draft_base(Some(base.into()));
                                    }
                                }
                            }
                            Route::Session { id, .. } => {
                                let id = id.clone();
                                let project = s.session(&id).map(|i| i.project.as_str().to_owned());
                                super::location_card::move_session(
                                    s,
                                    &id,
                                    &dir,
                                    project.as_deref(),
                                    Some(&root),
                                    pick,
                                );
                            }
                            _ => {}
                        }
                    } else if let Some((kind, branch)) = pick.split_once(':') {
                        switch(s, dir, branch.to_owned(), kind == "create");
                    }
                },
            );
        })
    });
}

fn switch(s: &App, dir: String, branch: String, create: bool) {
    let server = runtime::active(s).clone();
    s.job_after(Duration::ZERO, move |_| {
        let result = (|| {
            git(&dir, &["check-ref-format", "--branch", &branch])?;
            if !git(&dir, &["status", "--porcelain", "--untracked-files=normal"])?.is_empty() {
                return Err(
                    "This checkout has changes. Use a new worktree or clean it first.".to_owned(),
                );
            }
            if create {
                git(&dir, &["switch", "-c", &branch])?;
            } else if branch.starts_with("origin/")
                && git(
                    &dir,
                    &[
                        "show-ref",
                        "--verify",
                        "--quiet",
                        &format!("refs/heads/{branch}"),
                    ],
                )
                .is_err()
            {
                git(&dir, &["switch", "--track", "--", &branch])?;
            } else {
                git(&dir, &["switch", "--no-guess", "--", &branch])?;
            }
            git(&dir, &["branch", "--show-current"])
        })();
        Box::new(move |s, _| match result {
            Ok(name) => {
                let name = Some(name.trim().to_owned());
                s.sidebar_inbox
                    .branches
                    .updated_vcs(&server, &dir, name.clone(), false);
                super::location_card::branch_updated(s, &server, &dir, name);
            }
            Err(e) => status_toast::fail(s, "Could not switch branch", e),
        })
    });
}
