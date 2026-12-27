const ui = require("@opencode/ui");
const matches = require("./matches");

exports.create = (ctx, env) => {
    const query = ctx.CreateEditor("");
    const replacement = ctx.CreateEditor("");
    const line = ctx.CreateEditor("");
    const editor = env.editor;
    const refresh = () => env.panel?.Refresh();
    let mode = "closed";
    let sensitive = false;
    let regex = false;
    let status = "";
    let entire = false;
    let state = { phase: "idle" };

    function open(next, focus = true) {
        if (state.phase === "writing") { return; }
        state.doc?.RevealMatch("");
        state = { phase: "idle" };
        if (next === "closed") { entire = false; }
        mode = next;
        status = "";
        refresh();
        const field = next === "line" ? line : next === "closed" ? editor : query;
        if (focus) { field.Focus(); }
        if (field !== editor) {
            field.SetSelectionUtf16(0, field.Text().length);
        }
    }
    async function jump() {
        const edit = env.edit, doc = env.docs[edit.sid];
        const path = doc.VisiblePath() || edit.path;
        const n = Number(line.Text());
        const content = path === edit.path ? editor.Text() : (await env.Workspace.ReadFileAsync(path)).text;
        if (env.edit !== edit || mode !== "line") { return; }
        if (!Number.isInteger(n) || n < 1 || !content || n > content.split("\n").length) {
            status = "Line out of range";
            refresh();
            return;
        }
        open("closed", false);
        doc.RevealMatch(JSON.stringify({ path, line: n, removed: false, start: 0, end: 0, content }));
    }
    async function search(action) {
        const edit = env.edit, old = state;
        if (edit.phase !== "editing" || old.phase === "writing" || mode !== "find") { return; }
        const doc = env.docs[edit.sid], session = env.Sessions.Routed();
        if (!doc || session?.id !== edit.sid) { return; }
        const request = { phase: "searching", doc, edit, query: query.Text(), value: replacement.Text(), sensitive, regex, entire };
        state = request;
        const current = () => {
            const routed = env.Sessions.Routed();
            return state === request && env.edit === edit && routed?.id === edit.sid && routed.serverId === session.serverId
                && routed.directory === session.directory && doc.Source() === edit.source;
        };
        try {
            const hits = request.query ? await matches.collect(env, request, current) : [];
            if (!current()) { return; }
            if (!hits.length) {
                doc.RevealMatch("");
                status = request.query ? "No matches" : "";
                state = { phase: "idle" };
                return;
            }
            const at = action === "first" || !old.hit ? -1 : hits.findIndex(h => h.path === old.hit.path && h.line === old.hit.line
                && h.removed === old.hit.removed && h.start === old.hit.start && h.text === old.hit.text);
            const index = action === "prev" ? (at <= 0 ? hits.length - 1 : at - 1) : action === "next" ? (at + 1) % hits.length : Math.max(0, at);
            const hit = hits[index];
            if (action === "all" || action === "replace" && at >= 0) {
                const targets = action === "all" ? hits.filter(h => !h.removed) : hit.removed ? [] : [hit];
                if (!targets.length) { throw new Error("Removed lines are read-only"); }
                const snapshot = action === "all" ? JSON.stringify(targets.map(h => [h.path, h.line, h.start, h.end, h.text.slice(h.start, h.end)])) : undefined;
                if (action === "all" && (old.phase !== "confirm" || old.value !== request.value || old.edit !== edit || old.snapshot !== snapshot)) {
                    state = { phase: "confirm", doc, edit, hit, value: request.value, snapshot };
                    status = `${targets.length} matches in ${new Set(targets.map(h => h.path)).size} files`;
                    return;
                }
                request.phase = "writing";
                refresh();
                await matches.replace(env, request, targets, current);
                doc.RevealMatch("");
                state = { phase: "idle" };
                status = `Replaced ${targets.length}`;
                return;
            }
            const content = entire ? (hit.path === edit.path ? editor.Text() : (await env.Workspace.ReadFileAsync(hit.path)).text) : undefined;
            if (!current()) { return; }
            doc.RevealMatch(JSON.stringify({ path: hit.path, line: hit.line, removed: hit.removed, start: hit.start, end: hit.end, content }));
            state = { phase: "found", doc, hit };
            status = `${index + 1} / ${hits.length}${hit.removed ? " · Removed" : ""}`;
        } catch (error) {
            if (state === request) {
                state = { phase: "idle" };
                status = String(error);
                doc.RevealMatch("");
            }
        } finally {
            refresh();
        }
    }
    replacement.Changed.Connect(() => {
        if (state.phase === "confirm") { search("first"); }
    });
    query.Changed.Connect(() => search("first"));
    query.Submitted.Connect(() => search("next"));
    replacement.Submitted.Connect(() => search("replace"));
    line.Submitted.Connect(jump);
    for (const field of [query, replacement, line]) {
        field.KeyPressed.Connect((key) => {
            if (key.toLowerCase() === "escape") {
                open("closed");
            } else {
                search("prev");
            }
        });
    }
    editor.KeyPressed.Connect((key) => {
        const command = key.toLowerCase();
        if (["mod+f", "mod+alt+f", "ctrl+g"].includes(command)) {
            open(command === "ctrl+g" ? "line" : "find");
        }
    });
    const button = (key, text, onPress, active = false) => ui.button({ key: `search-${key}`, text, size: "small", disabled: state.phase === "writing", variant: active ? "neutral" : "ghost-muted", onPress });
    const field = (editor, key, placeholder) => ui.field({ key: `search-${key}`, editor, placeholder, label: placeholder, readOnly: state.phase === "writing", size: "small", grow: 1, minW: 80, keys: ["Escape", "Shift+Enter"] });
    function render() {
        const close = button("close", "×", () => open("closed"));
        const info = ui.text(status, { size: 12, color: "text-muted" });
        const row = { px: 8, gap: 4, align: "center", wrap: true };
        if (mode === "closed") {
            return [];
        }
        if (mode === "line") {
            return [ui.row(row, [field(line, "line", "Line number"), info, button("go", "Go", jump), close])];
        }
        return [ui.row(row, [field(query, "query", entire ? "Find in entire files" : "Find in hunks"), info,
            ui.iconButton({ key: "search-entire", icon: "file-document", size: "small", label: "Search entire files",
                help: `Search entire files: ${entire ? "on" : "off"}`, variant: entire ? "neutral" : "ghost-muted", disabled: state.phase === "writing",
                onPress() { entire = !entire; refresh(); return search("first"); } }),
            button("case", "Aa", () => { sensitive = !sensitive; search("first"); refresh(); }, sensitive),
            button("regex", ".*", () => { regex = !regex; search("first"); refresh(); }, regex),
            button("prev", "↑", () => search("prev")), button("next", "↓", () => search("next")), close]),
        ui.row({ ...row, mt: 8, mb: 6 }, [field(replacement, "replacement", "Replace"), button("one", "Replace", () => search("replace")), button("all", state.phase === "confirm" ? "Confirm all" : "Replace all", () => search("all"))])];
    }
    return { open, render };
};
