const ui = require("@opencode/ui");

exports.create = function (env, panel) {
    let visit = { phase: "away" };
    const drafts = new Map();
    const writing = new Map();
    const comparisons = new Map();
    const auto = (mode) => !mode || mode === "auto";
    async function statusFor(s) {
        if (env.Server.IsLocal()) {
            const status = await git(s, ["status", "--porcelain=v1", "-z", "--no-renames", "--untracked-files=normal"]);
            if (status != null) {
                return status.split("\0").filter(Boolean).map((row) => row.slice(3));
            }
        }
        const status = await env.Server.RequestAsync("GET", "/api/vcs/status", null, { directory: s.directory, server: s.serverId });
        return status.json?.data;
    }
    function scopeFor(s, rows) {
        const comparison = comparisons.get(s.id);
        if (comparison && (s.busy || comparison.server !== s.serverId || comparison.directory !== s.directory || comparison.messages !== s.messagesVersion
            || (!rows.length && !writing.has(comparison.file)) || rows.some((path) => !comparison.paths.has(path)))) {
            comparisons.delete(s.id);
        }
        return rows.length && !comparisons.has(s.id) ? "git" : "branch";
    }
    const refresh = () => env.panel?.Refresh();
    const current = (s) => env.routedId === s.id && env.Sessions.Routed()?.serverId === s.serverId;
    async function git(s, args) {
        if (!env.Server.IsLocal() || !current(s)) {
            return null;
        }
        const result = await env.Process.RunAsync({
            program: "/usr/bin/git", cwd: s.directory, args: ["--no-optional-locks", ...args], timeout: 10,
        });
        return result.ok ? result.stdout : null;
    }
    async function score(s, ref) {
        const stats = await git(s, ["diff", "--no-ext-diff", "--no-textconv", "--numstat", "--merge-base", ref, "--"]);
        if (stats == null) {
            return undefined;
        }
        let lines = 0;
        let files = 0;
        for (const row of stats.split("\n")) {
            if (row) {
                const [added, removed] = row.split("\t", 2);
                lines += (Number(added) || 0) + (Number(removed) || 0);
                files++;
            }
        }
        return { lines, files };
    }
    async function refreshMain(s, name = "main") {
        if (!env.Server.CanWrite() || !env.Server.IsLocal() || !current(s)
            || await git(s, ["remote", "get-url", "origin"]) == null) {
            return false;
        }
        const args = ["fetch", "--quiet", "--no-tags", "--no-prune", "--no-recurse-submodules",
            "--no-auto-gc", "--no-write-fetch-head", "--refmap=", "--", "origin", `+refs/heads/${name}:refs/remotes/origin/${name}`];
        for (let attempt = 0; attempt < 2 && current(s); attempt++) {
            const result = await env.Process.RunAsync({ program: "/usr/bin/git", cwd: s.directory, args,
                env: { GIT_TERMINAL_PROMPT: "0", GCM_INTERACTIVE: "never", LC_ALL: "C" }, timeout: 15 });
            if (result.ok || !/cannot lock ref/i.test(result.stderr || "")) {
                return result.ok;
            }
        }
        return false;
    }
    async function syncDefault(s, valid) {
        const allowed = () => valid() && !visit.busy && env.Server.CanWrite()
            && env.autoPull.Get()[s.projectId || s.directory] !== false;
        if (!allowed() || !env.Server.IsLocal()) {
            return false;
        }
        const paths = await git(s, ["rev-parse", "--path-format=absolute", "--git-dir", "--git-common-dir"]);
        const dirs = paths?.trim().split("\n");
        if (!dirs || dirs.length !== 2 || dirs[0] !== dirs[1]) {
            return false;
        }
        const head = (await git(s, ["symbolic-ref", "--quiet", "--short", "refs/remotes/origin/HEAD"]))?.trim() || (env.branch?.default && `origin/${env.branch.default}`);
        if (!head) {
            return false;
        }
        const name = head.slice("origin/".length);
        const onDefault = async () => head.startsWith("origin/")
            && (await git(s, ["symbolic-ref", "--quiet", "HEAD"]))?.trim() === `refs/heads/${name}`
            && (await git(s, ["rev-parse", "--symbolic-full-name", "@{upstream}"]))?.trim() === `refs/remotes/${head}`
            && await git(s, ["status", "--porcelain", "--untracked-files=normal", "--ignore-submodules=none"]) === "";
        if (!await onDefault() || !allowed() || !await refreshMain(s, name)) {
            return false;
        }
        const target = (await git(s, ["rev-parse", "--verify", "@{upstream}^{commit}"]))?.trim();
        if (target && /^[a-f0-9]{40,64}$/.test(target)
            && /^0\s+[1-9]\d*$/.test((await git(s, ["rev-list", "--left-right", "--count", `HEAD...${target}`]))?.trim())
            && await onDefault() && allowed()) {
            const result = await git(s, ["merge", "--ff-only", "--no-autostash", target]);
            if (result != null && valid()) {
                env.docs[s.id]?.Retry();
                env.Server.Invalidate("/api/vcs/status");
            }
        }
        return name === "main";
    }
    function revealChanges(token, sid, hasChanges) {
        const previous = token.changes;
        token.changes = hasChanges ? "present" : "empty";
        if (hasChanges && previous !== "present" && env.autoOpen.Get() && !env.Layout.Narrow()
            && env.Layout.PanelState("changes", sid) !== "visible") {
            const mode = env.Layout.RegionOpen(sid) ? "append" : "select";
            env.Layout.OpenPanel("changes", { sessionId: sid, background: true, mode });
        }
    }
    async function inspect(s, requested, localOnly = false) {
        const token = visit;
        const request = {};
        token.request = request;
        const options = { directory: s.directory, server: s.serverId };
        const vcs = await env.Server.RequestAsync("GET", "/api/vcs", null, options);
        const valid = () => visit === token && token.request === request && current(s);
        if (!valid()) {
            return;
        }
        if (vcs.json?.data?.provider !== "git" && (await git(s, ["rev-parse", "--is-inside-work-tree"]))?.trim() !== "true") {
            return;
        }
        if (!valid()) {
            return;
        }
        const rows = await statusFor(s);
        if (!valid() || !Array.isArray(rows)) {
            return;
        }
        const sid = s.id;
        env.branch = vcs.json?.data?.branch;
        const stored = env.source.Get(sid);
        const scope = scopeFor(s, rows);
        const mode = requested || stored.mode;
        const onMain = env.branch?.current === "main";
        const branch = mode === "branch" || (auto(mode) && (onMain || scope === "branch"));
        if (rows.length) {
            env.scopes[sid] = scope;
            revealChanges(token, sid, true);
        }
        const synced = !localOnly && !requested && !rows.length && await syncDefault(s, valid);
        const fetched = synced || (valid() && branch && !localOnly
            && (onMain || requested || stored.base !== "main") && await refreshMain(s));
        if (visit !== token || token.request !== request || !current(s)) {
            return;
        }
        const remote = await score(s, "refs/remotes/origin/main");
        const local = onMain && remote ? undefined : await score(s, "refs/heads/main");
        if (visit !== token || token.request !== request || !current(s)) {
            return;
        }
        const preferLocal = local && (!remote || local.lines < remote.lines
            || (local.lines === remote.lines && local.files < remote.files));
        env.bases = { main: local, originMain: remote, best: preferLocal ? "main" : remote ? "originMain" : "branch" };
        env.scopes[sid] = comparisons.has(sid) ? "branch" : scope;
        const latest = env.source.Get(sid);
        const base = onMain && remote ? "originMain" : latest.base || env.bases.best;
        revealChanges(token, sid, rows.length > 0 || env.bases[base]?.files > 0);
        if (!latest.mode || latest.mode === "auto" || latest.mode === "branch") {
            const doc = env.docs[sid];
            const source = panel().resolvedSource(env, sid, latest);
            if (doc && doc.Source() !== source) {
                doc.SetSource(source);
            } else if (doc && fetched && source === "originMain") {
                doc.Retry();
            }
        }
        refresh();
    }
    async function monitor(token) {
        if (token !== visit) {
            return;
        }
        try {
            const s = env.Sessions.Routed();
            const mode = env.source.Get(token.sid).mode;
            if (s && current(s) && !s.busy && ++token.ticks >= 20) {
                token.ticks = 0;
                await inspect(s);
            } else if (s && current(s) && (auto(mode) || env.autoOpen.Get())) {
                const rows = await statusFor(s);
                if (token === visit && Array.isArray(rows) && (env.scopes[s.id] !== scopeFor(s, rows)
                    || (rows.length && token.changes === "empty"))) {
                    await inspect(s, undefined, true);
                }
            }
        } finally {
            if (token === visit) {
                task.delay(3, () => monitor(token));
            }
        }
    }
    function changed(s) {
        if (s?.busy) { comparisons.delete(s.id); }
        if (!s || !env.Server.IsLive() || !current(s) || s.id.startsWith("ses_terminal_") || !s.directory) {
            return;
        }
        if (visit.phase !== "active") {
            visit = { phase: "active", sid: s.id, serverId: s.serverId, busy: s.busy, ticks: 0, changes: "unknown" };
            const token = visit;
            task.delay(3, () => monitor(token));
            task.spawn(() => inspect(s));
        } else if (visit.busy !== s.busy) {
            visit.busy = s.busy;
            selection = undefined;
            task.spawn(() => inspect(s, undefined, s.busy));
        }
    }
    function route(s) {
        if (visit.phase === "active" && s?.id === visit.sid && s.serverId === visit.serverId) {
            changed(s);
            return;
        }
        selection = undefined;
        if (env.commit && env.commit.sid !== s?.id) {
            env.commit.doc.Close();
            env.commit = null;
        }
        if (env.edit.phase === "editing" && env.edit.sid !== s?.id) {
            if (env.editor.Text() !== env.edit.original || writing.has(env.edit.file)) {
                drafts.set(env.edit.sid, env.edit);
            }
            env.edit = { phase: "closed" };
            env.editor.SetText("");
        }
        const draft = drafts.get(s?.id);
        if (draft && env.edit.phase === "closed" && env.Server.IsLocal()) {
            env.edit = draft;
            draft.bufferId = env.System.RandomId();
            env.editor.SetText(draft.text);
            drafts.delete(s.id);
        }
        visit = { phase: "away" };
        env.branch = null;
        env.bases = null;
        env.scopes = {};
        changed(s);
    }
    async function choose(sid, key) {
        const s = env.Sessions.Get(sid);
        if (!s || !current(s)) {
            return;
        }
        const stored = env.source.Get(sid);
        const mode = stored.mode || "auto";
        const items = [
            { id: "auto", title: "Auto", checked: mode === "auto" },
            { id: "branch", title: "Changes", checked: mode === "branch" },
            { id: "git", title: "Uncommitted", checked: mode === "git" },
            { id: "turn", title: "Latest turn", checked: mode === "turn" && !stored.messageId },
        ];
        const messages = await env.Server.RequestAsync("GET", `/api/session/${sid}/message?type=user&order=desc&limit=50`, null, { server: s.serverId });
        const turns = (messages.json?.data || []).map((m, i) => ({
            id: `turn:${m.id}`, title: (m.payload?.text || m.text || `Turn ${i + 1}`).slice(0, 64), checked: stored.messageId === m.id,
        }));
        if (turns.length) {
            items.push({ id: "turns", title: "Turn", children: turns });
        }
        const log = await git(s, ["log", "-30", "--format=%H %s"]);
        if (log) {
            const commits = log.trim().split("\n").map((line) => ({
                id: `commit:${line.slice(0, 40)}`, title: `${line.slice(0, 7)} ${line.slice(41, 98)}`,
            }));
            items.push({ id: "commits", title: "Commits", children: commits });
        }
        if (!current(s)) {
            return;
        }
        const picked = await env.Menu.OpenAsync({ anchorKey: key, items, minWidth: 164 });
        if (!picked || !current(s)) {
            return;
        }
        comparisons.delete(sid);
        if (picked.startsWith("commit:")) {
            const sha = picked.slice(7);
            if (!/^[a-f0-9]{40}$/.test(sha)) {
                return;
            }
            const patch = await git(s, ["show", "--format=", "--no-ext-diff", "--no-textconv", sha, "--"]);
            if (patch == null || !current(s)) {
                return;
            }
            const next = env.Diff.FromPatch(patch);
            env.commit?.doc.Close();
            env.commit = { sid, sha, doc: next };
        } else {
            if (picked === "auto" || picked === "branch") {
                await inspect(s, picked);
                if (!current(s)) {
                    return;
                }
            }
            const turn = picked.startsWith("turn:");
            panel().setSource(env, sid, turn ? "turn" : picked, turn ? picked.slice(5) : undefined);
        }
        refresh();
    }
    async function originalText(s, path, mode, kind) {
        if (kind === "add") { return ""; }
        const ref = mode === "main" ? "refs/heads/main" : mode === "originMain" ? "refs/remotes/origin/main" : env.branch?.default;
        if (mode !== "git" && !ref) { return undefined; }
        const base = mode === "git" ? "HEAD" : (await git(s, ["merge-base", "HEAD",
            ref]))?.trim();
        if (!base) {
            return undefined;
        }
        const old = await git(s, ["show", "--no-textconv", `${base}:${path}`]);
        return old != null && old.length <= 262144 && !/[\0\ufffd]/.test(old) ? old : undefined;
    }
    async function edit(s, path, source, kind, request) {
        if (drafts.size >= 8) {
            env.Toast.Info("Resolve a pending file conflict first");
            return;
        }
        const file = `${s.directory}/${path}`;
        const previous = env.edit;
        const read = await env.Workspace.ReadFileAsync(file);
        const old = read.text != null && read.text.length <= 262144 ? await originalText(s, path, source, kind) : undefined;
        if (selection !== request || env.edit !== previous || !current(s)) {
            return;
        }
        if (previous.phase === "editing" && (writing.has(previous.file) || env.editor.Text() !== previous.original)) {
            selection = undefined;
            return;
        }
        if (old === undefined || read.text == null || read.text.includes("\0") || read.text.includes("\ufffd")) {
            env.edit = { phase: "closed" };
            return;
        }
        env.editor.SetText(read.text);
        if (previous.sid !== s.id || previous.source !== source) { env.search.open("closed", false); }
        env.edit = { phase: "editing", sid: s.id, file, path, original: read.text, text: read.text, old,
            source, bufferId: env.System.RandomId() };
        refresh();
    }
    async function apply(state) {
        if (writing.has(state.file) || state.text === state.original) {
            return;
        }
        writing.set(state.file, state);
        try {
            while (state.text !== state.original) {
                const read = await env.Workspace.ReadFileAsync(state.file);
                if (read.text !== state.original || !env.Server.IsLocal() || !env.Server.CanWrite()) {
                    throw new Error(read.error || "File changed on disk or is unavailable. Your edit is still open.");
                }
                const text = state.text;
                if (text === state.original) {
                    break;
                }
                const result = await env.Workspace.WriteFileAsync(state.file, text);
                if (!result.ok) {
                    throw new Error(result.error || "Cannot write file");
                }
                state.original = text;
            }
            if (drafts.get(state.sid) === state) {
                drafts.delete(state.sid);
            }
            env.docs[state.sid]?.Retry();
        } catch (error) {
            comparisons.delete(state.sid);
            env.Toast.Error("Changes not applied", String(error));
        } finally {
            writing.delete(state.file);
            refresh();
        }
    }
    function applyCurrent() {
        const state = env.edit;
        if (state.phase === "editing" && state.sid === env.routedId) {
            state.text = env.editor.Text();
            const s = env.Sessions.Routed();
            if (state.text !== state.original && s?.id === state.sid && !s.busy && state.source !== "git" && auto(env.source.Get(s.id).mode)) {
                const paths = comparisons.get(s.id)?.paths || new Set();
                paths.add(state.path);
                comparisons.set(s.id, { server: s.serverId, directory: s.directory, messages: s.messagesVersion, paths, file: state.file });
                env.scopes[s.id] = "branch";
            }
            task.spawn(() => apply(state));
        }
    }
    env.editor.Changed.Connect(applyCurrent);
    env.applyCurrent = applyCurrent;
    env.editor.KeyPressed.Connect((key) => {
        if (key.toLowerCase() === "mod+s") {
            applyCurrent();
        }
    });
    async function chooseBase(s) {
        const stored = env.source.Get(s.id);
        const items = [{ id: "auto", title: "Auto · fewest changes", checked: !stored.base }];
        for (const id of ["originMain", "main"]) {
            const stat = env.bases?.[id];
            if (stat) {
                const label = id === "main" ? "main" : "origin/main";
                items.push({ id, title: `${label} · ${stat.lines} changed lines`, checked: stored.base === id });
            }
        }
        const base = await env.Menu.OpenAsync({ anchorKey: "review-base", items });
        if (base && current(s)) {
            if (base !== "main") {
                await inspect(s, "branch");
                if (!current(s)) {
                    return;
                }
            }
            const entry = { ...env.source.Get(s.id), base: base === "auto" ? undefined : base };
            env.source.Set(s.id, entry);
            panel().doc(env, s.id).SetSource(panel().resolvedSource(env, s.id, entry), entry.messageId);
            refresh();
        }
    }
    function baseButton(sid) {
        const source = panel().resolvedSource(env, sid, env.source.Get(sid));
        if ((source !== "main" && source !== "originMain") || env.commit?.sid === sid) {
            return null;
        }
        const s = env.Sessions.Get(sid);
        const target = source === "main" ? "main" : "origin/main";
        if (env.branch?.current === "main" && source === "originMain") {
            return ui.text("main → origin/main", { size: 12, color: "text-muted", noWrap: true });
        }
        return ui.button({ key: "review-base", size: "small", variant: "ghost-muted", text: `${env.branch?.current || "HEAD"} → ${target} ⌄`, onPress: () => chooseBase(s) });
    }
    function openButton(path) {
        if (!path || !env.Server.IsLocal() || /^(?:[\\/]|[a-z]:)/i.test(path) || path.split(/[\\/]/).includes("..")) {
            return null;
        }
        const apps = env.Workspace.OpenInApps();
        const app = apps.find(a => a.id === "zed") || apps.find(a => a.id === "vscode") || apps.find(a => a.id === "finder");
        if (!app) { return null; }
        const label = `${app.id === "finder" ? "Show" : "Open"} in ${app.name}`;
        return ui.iconButton({ key: "review-open", size: "small", variant: "ghost-muted", icon: "arrow-up-right",
            label, help: label, onPress: () => env.Workspace.OpenIn(app.id, path) });
    }
    function actions(sid, visible) {
        const state = env.edit;
        const s = env.Sessions.Get(sid);
        if (!s || !env.Server.IsLocal()) {
            return null;
        }
        const buttons = [];
        const quiet = { size: "small", variant: "ghost-muted" };
        if (state.sid === sid && state.phase === "editing") {
            buttons.push(ui.button({ ...quiet, key: "review-find", text: "Find & replace", onPress: () => env.search.open("find") }));
            buttons.push(ui.button({ ...quiet, key: "review-jump", text: "Go to line", onPress: () => env.search.open("line") }));
            const open = openButton(visible || state.path);
            if (open) { buttons.push(open); }
        }
        return buttons.length ? ui.row({ gap: 4, px: 8, py: 4, align: "center" }, buttons) : null;
    }
    function tools(sid, path) {
        const s = env.Sessions.Get(sid);
        if (!s) { return []; }
        const quiet = { size: "small", variant: "ghost-muted" };
        const buttons = [];
        const open = openButton(path);
        if (open) { buttons.push(open); }
        buttons.push(ui.iconButton({ ...quiet, key: "review-wrap", icon: "text-wrap", label: "Wrap lines", help: "Wrap lines", variant: env.style.Get().wrap === false ? "ghost-muted" : "neutral", onPress() {
            const style = env.style.Get();
            env.style.Set({ ...style, wrap: style.wrap === false });
            refresh();
        } }));
        buttons.push(ui.iconButton({ ...quiet, key: "review-refresh", icon: "refresh", label: "Refresh", help: "Refresh", onPress: async () => {
            selection = undefined;
            await inspect(s);
            env.docs[sid]?.Retry();
        } }));
        return buttons;
    }
    let selection;
    function editCurrent(sid, path, source, kind) {
        if (sid !== env.routedId || !env.Server.IsLocal() || !env.Server.CanWrite()) { return; }
        const next = JSON.stringify([sid, path, source]);
        if (next === selection) { return; }
        const state = env.edit;
        if (state.phase === "editing" && (writing.has(state.file) || env.editor.Text() !== state.original)) { return; }
        selection = next;
        if (!path || kind === "del" || path.startsWith("/") || path.split("/").includes("..") || !["git", "main", "originMain", "branch"].includes(source)) {
            env.edit = { phase: "closed" };
            return;
        }
        if (state.source !== source) {
            env.edit = { phase: "closed" };
        }
        task.spawn(async () => {
            const s = env.Sessions.Routed();
            if (selection === next && s?.id === sid) {
                await edit(s, path, source, kind, next);
            }
        });
    }
    function canReplace(state) {
        return env.edit === state && state.phase === "editing" && !writing.size && !drafts.size
            && env.editor.Text() === state.original && env.Server.IsLocal() && env.Server.CanWrite();
    }
    return { route, changed, choose, actions, baseButton, editCurrent, tools, canReplace };
};
