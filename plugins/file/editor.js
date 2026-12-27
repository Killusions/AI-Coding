const ui = require("@opencode/ui");

exports.create = (ctx, workspace, sessions, refresh) => {
    const server = ctx.GetService("Server");
    const toast = ctx.GetService("Toast");
    const editor = ctx.CreateEditor("");
    const query = ctx.CreateEditor("");
    let current = { phase: "closed" };
    let find = { phase: "closed" };
    let reveal = 0;

    function select(start, stop) {
        editor.SetSelectionUtf16(start, stop);
        reveal++;
        refresh();
    }
    function search(delta) {
        const needle = query.Text();
        const pattern = needle.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
        const re = new RegExp(pattern, "giu");
        const text = editor.Text();
        const target = delta && find.phase === "open" && find.count ? (find.index + delta + find.count) % find.count : 0;
        let count = 0, match, start;
        while (needle && (match = re.exec(text))) {
            if (!count || count === target) { start = match.index; }
            count++;
        }
        const index = target < count ? target : 0;
        find = { phase: "open", index, count };
        if (count) {
            select(start, start + needle.length);
        } else {
            const caret = editor.SelectionUtf16().stop;
            editor.SetSelectionUtf16(caret, caret);
            refresh();
        }
    }
    function showFind() {
        search(0);
        query.Focus();
        query.SetSelectionUtf16(0, query.Text().length);
    }
    function closeFind() {
        find = { phase: "closed" };
        refresh();
        editor.Focus();
    }
    editor.KeyPressed.Connect(showFind);
    query.Changed.Connect(() => search(0));
    query.Submitted.Connect(() => search(1));
    query.KeyPressed.Connect(key => key.toLowerCase() === "escape" ? closeFind() : search(-1));

    const writable = () => server.IsLocal() && server.CanWrite();
    const isRouted = (state) => {
        const session = sessions.Routed();
        return session?.id === state.session && session.directory === state.directory;
    };

    const matches = (props, path) => current.session === props.sessionId && current.directory === props.directory && current.path === path;
    function open(props, path, doc, hit) {
        if (matches(props, path)) {
            if (current.phase === "loading" && hit) { current.hit = hit; }
            if (hit && ["editing", "preview"].includes(current.phase)) {
                current.phase = "editing";
                select(hit.start, hit.stop);
                editor.Focus();
            }
            return;
        }
        if (current.phase === "saving" || current.phase === "conflict") { return; }
        const state = { phase: "loading", session: props.sessionId, directory: props.directory, path, doc, hit };
        find = { phase: "closed" };
        current = state;
        task.spawn(() => load(state));
    }
    async function load(state) {
        if (current !== state) { return; }
        if (!isRouted(state) || !writable()) {
            current = { phase: "closed" };
            return;
        }
        const read = await workspace.ReadFileAsync(state.path);
        if (current !== state) {
            return;
        }
        if (!isRouted(state) || !writable()) {
            current = { phase: "closed" };
            return;
        }
        if (typeof read.text !== "string"
            || read.text.length > 1048576 || /[\x00\ufffd]/.test(read.text)) {
            current = { phase: "viewer", session: state.session, directory: state.directory, path: state.path };
            refresh();
            return;
        }
        editor.SetText(read.text);
        state.original = read.text;
        state.phase = "editing";
        const hit = state.hit;
        select(hit?.start || 0, hit?.stop || 0);
        if (hit) { editor.Focus(); }
    }

    editor.Changed.Connect(async () => {
        const state = current;
        if (state.phase !== "editing" || editor.Text() === state.original) {
            return;
        }
        state.phase = "saving";
        try {
            while (editor.Text() !== state.original) {
                if (!writable() || !isRouted(state)) {
                    throw new Error("Return to the file's session to apply the edit");
                }
                const read = await workspace.ReadFileAsync(state.path);
                if (read.text !== state.original || !writable() || !isRouted(state)) {
                    throw new Error(read.error || "File changed on disk or is unavailable");
                }
                const text = editor.Text();
                const result = await workspace.WriteFileAsync(state.path, text);
                if (!result.ok) {
                    throw new Error(result.error || "Cannot write file");
                }
                state.original = text;
            }
            state.phase = "editing";
            if (isRouted(state)) {
                state.doc.Reload();
            }
        } catch (error) {
            state.phase = "conflict";
            toast.Error("Changes not applied", String(error));
        } finally {
            refresh();
        }
    });

    function render(props, path, doc) {
        if (!matches(props, path) && props.active && writable() && !doc.Missing() && !doc.Binary()
            && !/^(?:\/|[a-z]:|\w+:\/\/)/i.test(path)) {
            open(props, path, doc);
        }
        if (!matches(props, path) || ["loading", "viewer"].includes(current.phase)) {
            return ui.codeView({ doc, grow: 1 });
        }
        const preview = current.phase === "preview";
        const conflict = current.phase === "conflict";
        const editing = !preview;
        const wrap = editing && doc.WrapLines();
        if (preview) { doc.inlinePreview = "1"; }
        return ui.col({ w: "full", grow: 1, minH: 0 }, [
            ui.row({ w: "full", align: "center", px: 8, gap: 4, wrap: false }, [
                ui.text(path, { grow: 1, minW: 0, shrink: true, noWrap: true, fadeOut: true }),
                ...(editing ? [
                    ui.iconButton({ key: "file-wrap", icon: "text-wrap", label: "Wrap lines", help: "Wrap lines",
                        size: "small", variant: wrap ? "neutral" : "ghost-muted", onPress: () => doc.ToggleWrap() }),
                    ui.button({ key: "file-find", variant: "ghost-muted", size: "small", text: "Find", onPress: showFind }),
                ] : []),
                ...(conflict || preview || doc.CanPreview() ? [ui.button({ key: "file-edit", variant: "ghost-muted", size: "small",
                    text: conflict ? "Discard local edit" : preview ? "Edit" : "Preview",
                    disabled: current.phase === "saving",
                    onPress() {
                        if (!matches(props, path) || current.phase === "saving" || current.phase === "conflict" && !conflict) { return; }
                        if (conflict || preview) {
                            current = { phase: "closed" };
                            open(props, path, doc);
                        } else {
                            find = { phase: "closed" };
                            current.phase = "preview";
                            doc.ShowPreview();
                        }
                        refresh();
                    },
                })] : []),
            ]),
            ...(editing && find.phase === "open" ? [ui.row({ w: "full", px: 8, gap: 6, align: "center" }, [
                ui.field({ key: "file-find-input", editor: query, label: "Find", placeholder: "Find", keys: ["Escape", "Shift+Enter"], size: "small", grow: 1, minW: 0 }),
                ui.text(find.count ? `${find.index + 1} / ${find.count}` : "0 / 0", { size: 12, color: "text-muted" }),
                ...[["prev", "↑", () => search(-1)], ["next", "↓", () => search(1)], ["close", "×", closeFind]].map(
                    ([key, text, onPress]) => ui.button({ key: `file-find-${key}`, text, size: "small", variant: "ghost-muted", onPress })),
            ])] : []),
            editing
                ? ui.field({ key: "file-editor", editor, codePath: path, label: `Edit ${path}`, multiline: true,
                    keys: ["Mod+F"], diffReveal: reveal, diffWrap: wrap,
                    mono: true, lineNumbers: true, readOnly: conflict || !writable(), grow: 1, minW: 0, minH: 0 })
                : ui.codeView({ doc, grow: 1 }),
        ]);
    }
    render.close = (props, path) => {
        if (matches(props, path) && current.phase !== "saving" && current.phase !== "conflict") {
            current = { phase: "closed" };
            find = { phase: "closed" };
        }
    };
    render.reveal = (props, hit) => {
        if (!writable()) { return; }
        return open(props, hit.path, workspace.OpenDocument(hit.path), hit);
    };
    return render;
};
