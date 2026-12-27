const ui = require("@opencode/ui");

exports.register = (ctx, { Sessions, Workspace, Layout, editor }) => {
    const Process = ctx.GetService("Process");
    const Server = ctx.GetService("Server");
    const query = ctx.CreateEditor("");
    const replacement = ctx.CreateEditor("");
    const options = { sensitive: false, regex: false, ignored: false };
    let state = { phase: "idle" };
    const busy = () => state.phase === "writing" || state.phase === "searching";
    const current = (request) => {
        const session = Sessions.Routed();
        return session?.id === request.id && session.directory === request.directory
            && session.serverId === request.serverId && Server.IsLocal();
    };
    function show(next) {
        state = next;
        panel.Refresh();
    }
    async function worker(request, edit) {
        const result = await Process.RunAsync({ program: "kac-search-files", cwd: request.directory,
            stdin: JSON.stringify({ ...request, edit }), timeout: 30, env: { LC_ALL: "C" } });
        if (!result.ok) {
            throw new Error(result.timedOut ? "Search timed out" : result.error || result.stderr || "Search failed");
        }
        const reply = JSON.parse(result.stdout);
        if (reply.error) { throw new Error(reply.error); }
        return reply;
    }
    async function find(note = "") {
        const session = Sessions.Routed();
        if (!session || !Server.IsLocal() || !query.Text() || busy()) { return; }
        const { id, serverId, directory } = session;
        const request = { id, serverId, directory, query: query.Text(), ...options };
        const pending = { phase: "searching", request };
        show(pending);
        try {
            const result = await worker(request);
            if (state === pending) {
                show({ phase: "results", ...result, request, selected: 0, note });
            }
        } catch (error) {
            if (state === pending) { show({ phase: "error", note: String(error) }); }
        }
    }
    function reveal(index) {
        const hit = state.hits[index];
        const { id, directory } = state.request;
        show({ ...state, phase: "results", selected: index });
        Workspace.OpenFile(id, hit.path, { startLine: hit.line, endLine: hit.line });
        return editor.reveal({ sessionId: id, directory }, hit);
    }
    function move(delta) {
        if (state.phase !== "results" || !state.hits.length || !current(state.request)) { return; }
        return reveal((state.selected + delta + state.hits.length) % state.hits.length);
    }
    async function replace(all) {
        if (!["results", "confirm"].includes(state.phase) || !state.hits.length || !current(state.request) || !Server.CanWrite()) { return; }
        if (all && state.truncated) { return; }
        if (all && state.phase !== "confirm") {
            show({ ...state, phase: "confirm" });
            return;
        }
        const { request, hits, selected } = state;
        const value = replacement.Text();
        const files = all ? [...new Map(hits.map(hit => [hit.path, hit])).values()] : [hits[selected]];
        const active = { phase: "writing", request };
        show(active);
        let written = 0;
        const check = () => {
            if (state !== active || !current(request) || !Server.CanWrite()) { throw new Error("Workspace changed"); }
        };
        try {
            for (const hit of files) {
                check();
                const read = await Workspace.ReadFileAsync(hit.path);
                if (typeof read.text !== "string") { throw new Error(read.error || `Cannot read ${hit.path}`); }
                check();
                const edit = await worker(request, { text: read.text, hash: hit.hash, start: all ? undefined : hit.start, value });
                check();
                if ((await Workspace.ReadFileAsync(hit.path)).text !== read.text) { throw new Error(`${hit.path} changed on disk`); }
                check();
                const result = await Workspace.WriteFileAsync(hit.path, edit.text);
                if (!result.ok) { throw new Error(result.error || `Cannot write ${hit.path}`); }
                written++;
            }
            check();
            state = { phase: "idle" };
            await find(`Replaced ${all ? hits.length : 1}`);
        } catch (error) {
            if (state === active) { show({ phase: "error", note: `${error} · ${written} files written` }); }
        }
    }
    query.Changed.Connect(() => {
        if (state.phase !== "writing") { show({ phase: "idle" }); }
    });
    replacement.Changed.Connect(() => {
        if (state.phase === "confirm") { show({ ...state, phase: "results" }); }
    });
    query.Submitted.Connect(() => state.phase === "results" && current(state.request) ? move(1) : find());
    query.KeyPressed.Connect(() => move(-1));
    replacement.Submitted.Connect(() => replace(false));
    const button = (key, text, onPress, disabled = false, help = text) => ui.button({
        key: `files-${key}`, text, help, size: "small", variant: key === "find" ? "neutral" : "ghost-muted", disabled: busy() || disabled, onPress,
    });
    const step = (delta, label, disabled) => ui.iconButton({
        key: delta < 0 ? "files-prev" : "files-next", icon: delta < 0 ? "arrow-left" : "arrow-right",
        label, help: label, size: "small", variant: "ghost-muted", disabled: busy() || disabled, onPress: () => move(delta),
    });
    const toggle = (key, label, text) => {
        const props = {
            key: `files-${key}`, label, help: `${label}: ${options[key] ? "on" : "off"}`, size: "small",
            variant: options[key] ? "neutral" : "ghost-muted", disabled: busy(),
            onPress() {
                options[key] = !options[key];
                show({ phase: "idle" });
                if (query.Text()) { return find(); }
            },
        };
        return text ? ui.button({ ...props, text }) : ui.iconButton({ ...props, icon: options[key] ? "eye" : "outline-eye-slash" });
    };
    const panel = ctx.AddPanel({
        id: "search", title: "Search files", icon: "magnifying-glass", launcher: false, width: 480,
        onClose() { state = { phase: "idle" }; },
        render(view, props) {
            if (!Server.IsLocal()) { return ui.text("Search files requires a local workspace"); }
            const visible = state.request?.id === props.sessionId && state.request.directory === props.directory && current(state.request);
            const hits = visible && state.hits || [];
            const locked = !hits.length || !Server.CanWrite();
            const row = { w: "full", align: "center", gap: 4 };
            const bar = { ...row, h: 36, pl: 10, pr: 6 };
            const field = { variant: "bare", grow: 1, minW: 0, ml: 4, readOnly: state.phase === "writing" };
            const rows = [];
            const matchFill = ui.hex(view.dark ? "#574622" : "#ffebac");
            const matchInk = ui.hex(view.dark ? "#ffe198" : "#654400");
            const page = Math.floor((state.selected || 0) / 50) * 50;
            for (let i = page; i < Math.min(page + 50, hits.length); i++) {
                const hit = hits[i];
                const label = `${hit.path}:${hit.line}`;
                if (i === page || hits[i - 1].path !== hit.path) {
                    const split = hit.path.lastIndexOf("/") + 1;
                    const name = hit.path.slice(split);
                    rows.push(ui.row({ w: "full", px: 6, pt: 12, pb: 6, gap: 6, align: "center" }, [
                        ui.icon(`file:${name}`, { size: 15, color: "text-interactive" }),
                        ui.text(name, { size: 13, weight: "medium", color: "text-strong", noWrap: true, fadeOut: true, shrink: true }),
                        ui.text(hit.path.slice(0, split), { size: 12, color: "text-weak", noWrap: true, fadeOut: true, shrink: true, minW: 0 }),
                    ]));
                }
                const snippet = { mono: true, size: 12, lineHeight: 18, noWrap: true, fadeOut: true };
                rows.push(ui.row({ key: `files-result-${i}`, w: "full", px: 6, py: 5, radius: 5, align: "center", role: "button", label,
                    fill: i === state.selected ? "surface-selected" : undefined,
                    onPress() {
                        if (busy() || state.hits !== hits || !current(state.request)) { return; }
                        return reveal(i);
                    },
                }, [
                    ui.text(String(hit.line), { ...snippet, w: 44, color: i === state.selected ? "text-interactive" : "text-weak" }),
                    ui.text(hit.before, { ...snippet, shrink: true, color: "text-muted" }),
                    ui.row({ fill: matchFill, radius: 3, shrink: false }, [
                        ui.text(hit.focus || "│", { ...snippet, color: matchInk, weight: "medium", shrink: true }),
                    ]),
                    ui.text(hit.after, { ...snippet, shrink: true, minW: 0, color: "text-muted" }),
                ]));
            }
            const status = state.phase === "searching" ? "Searching…" : state.phase === "writing" ? "Replacing…"
                : state.phase === "error" ? state.note : visible ? [state.note, hits.length ? `${state.selected + 1} / ${hits.length}` : "No matches",
                    state.truncated && "First 500 only · refine search to replace all", state.skipped && `${state.skipped} large or unreadable files skipped`].filter(Boolean).join(" · ")
                    : undefined;
            return ui.col({ w: "full", h: "full", pad: 10, gap: 6 }, [
                ui.col({ w: "full", radius: 8, border: "border-weak", borderWidth: 1, fill: "surface-1" }, [
                    ui.row(bar, [
                        ui.icon("magnifying-glass", { size: 14, color: "icon-weak" }),
                        ui.field({ ...field, key: "files-query", editor: query, label: "Find", placeholder: "Find in files", keys: ["Shift+Enter"] }),
                        toggle("sensitive", "Match case", "Aa"), toggle("regex", "Use regular expression", ".*"),
                        step(-1, "Previous match (Shift+Enter)", !hits.length), step(1, "Next match (Enter)", !hits.length),
                        button("find", "Search", () => find(), !query.Text(), "Search workspace (Enter)"),
                    ]),
                    ui.divider({ color: "border-weak" }),
                    ui.row(bar, [
                        ui.icon("edit", { size: 14, color: "icon-weak" }),
                        ui.field({ ...field, key: "files-replacement", editor: replacement, label: "Replace", placeholder: "Replace with" }),
                        toggle("ignored", "Include ignored files"),
                        button("replace", "Replace", () => replace(false), locked, "Replace selected match (Enter)"),
                        button("all", state.phase === "confirm" ? `Confirm ${hits.length}` : "Replace all", () => replace(true), locked || state.truncated, "Replace all matches"),
                    ]),
                ]),
                ...(status ? [ui.text(status, { role: "status", px: 6, size: 12, color: state.phase === "error" ? "status-danger" : "text-muted", wrap: true })] : []),
                ui.col({ key: `files-hits-${page}`, w: "full", grow: 1, minH: 0, scrollY: true }, rows),
                ...(hits.length > 50 ? [ui.row(row, [button("back", "Previous 50", () => show({ ...state, selected: page - 50 }), !page),
                    button("more", "Next 50", () => show({ ...state, selected: page + 50 }), page + 50 >= hits.length)])] : []),
            ]);
        },
    });
    return (sid = Sessions.Routed()?.id) => {
        if (sid) {
            Layout.OpenPanel("search", { sessionId: sid, pane: "side", mode: "open" });
            query.Focus();
            query.SetSelectionUtf16(0, query.Text().length);
        }
    };
};
