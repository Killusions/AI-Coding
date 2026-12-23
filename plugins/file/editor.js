const ui = require("@opencode/ui");

exports.create = (ctx, workspace, sessions, refresh) => {
    const server = ctx.GetService("Server");
    const toast = ctx.GetService("Toast");
    const editor = ctx.CreateEditor("");
    let current = { phase: "closed" };

    const writable = () => server.IsLocal() && server.CanWrite();
    const isRouted = (state) => {
        const session = sessions.Routed();
        return session?.id === state.session && session.directory === state.directory;
    };

    async function open(props, path, doc) {
        if (current.phase === "saving" || current.phase === "conflict") {
            toast.Info("Finish editing the previous file first");
            return;
        }
        const state = { phase: "loading", session: props.sessionId, directory: props.directory, path, doc };
        current = state;
        refresh();
        const read = await workspace.ReadFileAsync(path);
        if (current !== state) {
            return;
        }
        if (!isRouted(state) || !writable() || typeof read.text !== "string"
            || read.text.length > 262144 || /[\x00\ufffd]/.test(read.text)) {
            current = { phase: "closed" };
            refresh();
            toast.Error("Cannot edit file", read.error || "Select a local text file under 256 KiB");
            return;
        }
        editor.SetText(read.text);
        state.original = read.text;
        state.phase = "editing";
        refresh();
        editor.Focus();
    }

    editor.Changed.Connect(async () => {
        const state = current;
        if (!["editing", "conflict"].includes(state.phase) || editor.Text() === state.original) {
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

    return function render(props, path, doc) {
        const same = current.session === props.sessionId && current.directory === props.directory && current.path === path;
        const editing = same && current.phase !== "loading";
        if (!editing && (!writable() || doc.Missing() || doc.Binary())) {
            return ui.codeView({ doc, grow: 1 });
        }
        return ui.col({ w: "full", grow: 1, minH: 0 }, [
            ui.row({ w: "full", align: "center", px: 8, gap: 8 }, [
                ui.text(path, { shrink: true, fadeOut: true }),
                ui.spacer(),
                ui.button({ key: "file-edit", variant: "ghost-muted", size: "small",
                    text: editing ? current.phase === "conflict" ? "Discard local edit" : "Done" : "Edit file",
                    disabled: same && ["loading", "saving"].includes(current.phase),
                    onPress() {
                        if (!editing) {
                            return open(props, path, doc);
                        }
                        current = { phase: "closed" };
                        doc.Reload();
                        refresh();
                    },
                }),
            ]),
            editing
                ? ui.field({ key: "file-editor", editor, codePath: path, label: `Edit ${path}`, multiline: true,
                    mono: true, lineNumbers: true, readOnly: !writable(), grow: 1, minW: 0, minH: 0 })
                : ui.codeView({ doc, grow: 1 }),
        ]);
    };
};
