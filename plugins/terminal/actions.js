const ui = require("@opencode/ui");

exports.register = (ctx, { Sessions, Terminal, Server, Toast, System, Tabs }) => {
    const Store = ctx.GetService("Store");
    const Menu = ctx.GetService("Menu");
    const Layout = ctx.GetService("Layout");
    const Dialog = ctx.GetService("Dialog");
    const defaults = Store.Value("profileActions", []);
    const actions = Store.Value("actions", {});
    const last = Store.Value("lastAction", {});
    const name = ctx.CreateEditor("");
    const command = ctx.CreateEditor("");
    const position = ctx.CreateEditor("");
    const project = (s) => JSON.stringify([s.serverId, s.projectId || s.directory]);
    const list = (key) => actions.Get()[key] ?? actions.Get().global ?? defaults.Get();
    const primary = (key, entries) => entries.find((a) => a.id === last.Get()[key])
        ?? entries.find((a) => !a.runOnWorktreeCreate && !a.runOnSettle)
        ?? entries.find((a) => !a.runOnSettle);
    const current = (s) => {
        if (s.id.startsWith("draft_")) {
            return Tabs.List().some((tab) => tab.active && tab.id === s.id && tab.directory === s.directory && tab.server === s.serverId);
        }
        const active = Sessions.Routed();
        return active?.id === s.id && active.serverId === s.serverId && active.directory === s.directory;
    };

    function run(s, action) {
        if (!current(s)) {
            Toast.Info("Thread changed. Choose the action again");
            return;
        }
        if (!Server.IsLocal()) {
            Toast.Info("Actions require a local server. Check local-servers.json for this connection");
            return;
        }
        if (!Terminal.Available() || !Server.CanWrite()) {
            Toast.Info("Terminal input is disabled in this read-only window");
            return;
        }
        try {
            if (s.id.startsWith("draft_")) {
                Terminal.StartDraft(s.id, "action", action.id);
                return;
            }
            const idle = !action.stopOnSettle && Terminal.IdleForAction?.(s.id);
            const pty = idle ? Terminal.Attach(idle) : Terminal.Create({ directory: s.directory, cwd: s.directory, title: action.name });
            if (!pty) {
                Toast.Error("Terminal unavailable", "Select the thread and try again");
                return;
            }
            Layout.OpenPanel("main", { sessionId: s.id, instance: pty.Id, pane: "bottom", background: true, mode: "select" });
            pty.Write(`\x1b[200~${action.command}\x1b[201~\r`);
            last.Set({ ...last.Get(), [project(s)]: action.id });
        } catch (error) {
            Toast.Error("Could not run action", String(error));
        }
    }

    function edit(scope, item) {
        const entries = list(scope);
        position.SetText(String(item ? entries.findIndex(a => a.id === item.id) + 1 : entries.length + 1));
        name.SetText(item?.name || "");
        command.SetText(item?.command || "");
        Dialog.Open("action", { scope, id: item?.id });
    }
    ctx.AddDialog({
        id: "action", title: "Terminal action", size: "normal",
        render(_view, props) {
            const { scope, id } = props.data;
            const count = list(scope).length + (id ? 0 : 1);
            const save = (remove) => {
                const entries = list(scope).slice();
                const index = entries.findIndex((item) => item.id === id);
                if (remove) {
                    if (index < 0) { return; }
                    entries.splice(index, 1);
                } else {
                    const title = name.Text().trim();
                    const script = command.Text().trim();
                    if (!title || !script) { Toast.Info("Enter a name and a command"); return; }
                    const target = Number(position.Text());
                    if (!Number.isInteger(target) || target < 1 || target > count) {
                        Toast.Info(`Choose a position from 1 to ${count}`);
                        return;
                    }
                    const action = {
                        ...entries[index], id: id || System.RandomId(), name: title, command: script,
                    };
                    if (index >= 0) { entries.splice(index, 1); }
                    entries.splice(target - 1, 0, action);
                }
                actions.Set({ ...actions.Get(), [scope]: entries });
                Dialog.Close();
            };
            return ui.col({ pad: 16, gap: 12, w: "full" }, [
                ui.row({ gap: 8, align: "center" }, [
                    ui.text(scope === "global" ? "All projects" : "This project"),
                    ui.spacer(),
                    ui.text("Position"),
                    ui.field({ editor: position, label: "Action position", w: 52, size: "small" }),
                    ui.text(`of ${count}`, { color: "text-muted" }),
                ]),
                ui.field({ editor: name, label: "Name", placeholder: "Action name" }),
                ui.field({ editor: command, label: "Command", placeholder: "Shell command", multiline: true, h: 104 }),
                ui.row({ gap: 8 }, [
                    ...(id ? [ui.button({ text: "Delete", variant: "danger", onPress: () => save(true) })] : []),
                    ui.button({ text: "Cancel", onPress: () => Dialog.Close() }),
                    ui.button({ text: "Save", variant: "primary", onPress: () => save(false) }),
                ]),
            ]);
        },
    });

    async function choose(s, anchorKey) {
        const key = project(s);
        const entries = list(key);
        const selectedAction = primary(key, entries);
        const items = entries.map((a, i) => ({ id: `run:${i}`, title: a.name, checked: a === selectedAction }));
        items.push({ id: "project", title: "Edit project actions…" }, { id: "global", title: "Edit global actions…" });
        const choice = await Menu.OpenAsync({ anchorKey, items, minWidth: 220 });
        if (!choice || !current(s)) { return; }
        if (choice.startsWith("run:")) {
            run(s, entries[Number(choice.slice(4))]);
            return;
        }
        const scope = choice === "global" ? "global" : key;
        const available = list(scope);
        const options = available.map((a, i) => ({ id: String(i), title: a.name }));
        options.push({ id: "add", title: "Add action…" });
        if (actions.Get()[scope]) {
            options.push({ id: "reset", title: scope === "global" ? "Restore profile actions" : "Use global actions" });
        }
        const selected = await Menu.OpenAsync({ anchorKey, items: options, minWidth: 220 });
        if (!selected || !current(s)) { return; }
        if (selected === "reset") {
            const updated = { ...actions.Get() };
            delete updated[scope];
            actions.Set(updated);
        } else {
            edit(scope, selected === "add" ? undefined : available[Number(selected)]);
        }
    }

    ctx.AddCommand({
        id: "add-global-action", title: "Add global action", hidden: true,
        run() { edit("global"); },
    });
    ctx.AddCommand({
        id: "draft-action", title: "Run new thread action", hidden: true,
        run(input) {
            const { session, action } = JSON.parse(input);
            const s = Sessions.Routed();
            if (s?.id !== session) { return; }
            const entry = list(project(s)).find((item) => item.id === action);
            if (entry) { run(s, entry); } else { Toast.Info("Action changed. Choose it again"); }
        },
    });

    ctx.AddSlot({
        at: "session.header", id: "actions", order: 12,
        render(_view, props) {
            const s = props.sessionId.startsWith("draft_") ? { ...props, id: props.sessionId } : Sessions.Get(props.sessionId);
            if (!s || !s.directory || s.id.startsWith("ses_terminal_")) { return null; }
            const key = project(s);
            const selected = primary(key, list(key));
            const anchor = "thread-actions";
            const menu = () => choose(s, anchor);
            return ui.row({ key: "thread-action-split", h: 26, align: "center", radius: 6, border: "border-weak", borderWidth: 1 }, [
                ui.button({ key: "thread-action-primary", size: "small", text: selected?.name || "Actions", icon: selected ? "play" : undefined, maxW: 160, variant: "ghost",
                    help: selected ? `Run ${selected.name}` : "Project actions", onPress: selected ? () => run(s, selected) : menu }),
                ui.row({ w: 1, h: 16, fill: "border-weak" }, []),
                ui.iconButton({ key: anchor, size: "small", icon: "chevron-down", label: "Choose action", variant: "ghost-muted", onPress: menu }),
            ]);
        },
    });
};
