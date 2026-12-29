// Desktop's built-in terminal plugin (`packages/gui-plugins/src/terminal`): one tab per terminal of
// the session (`terminal:<pty id>`), titled as Desktop titles them, Toggle terminal (Ctrl+`) and
// New terminal (Ctrl+Alt+T), the + menu's Terminal row, and the narrow window's Terminal view.
// The shells, their screens and their keys are the host's terminal engine's (`Terminal`).

const plugin = require("@opencode/plugin");
const ui = require("@opencode/ui");

// Default titles, including those of releases that created them in the interface language
// (title.ts): "Terminal 2" reads as the language's own.
const NUMBERED = [
    ["Terminal ", ""],
    ["محطة طرفية ", ""],
    ["Терминал ", ""],
    ["ターミナル ", ""],
    ["터미널 ", ""],
    ["เทอร์มินัล ", ""],
    ["终端 ", ""],
    ["終端機 ", ""],
];

// The number of a default title such as "Terminal 2" (`titleNumber`).
function titleNumber(title) {
    for (const parts of NUMBERED) {
        const before = parts[0];
        if (title.startsWith(before)) {
            const digits = title.slice(before.length);
            if (/^[1-9]\d*$/.test(digits)) {
                return Number(digits);
            }
        }
    }
    return null;
}

module.exports = plugin.defineWindow((ctx) => {
    const I18n = ctx.GetService("I18n");
    const Sessions = ctx.GetService("Sessions");
    const Terminal = ctx.GetService("Terminal");
    const Server = ctx.GetService("Server");
    const Tabs = ctx.GetService("Tabs");
    const Menu = ctx.GetService("Menu");
    const Toast = ctx.GetService("Toast");
    const System = ctx.GetService("System");
    require("./actions").register(ctx, { Sessions, Terminal, Server, Toast, System, Tabs });

    ctx.AddSlot({
        at: "session.header", id: "terminal", order: 15,
        render(_view, props) {
            if (props.sessionId?.startsWith("draft_")) {
                const anchorKey = "draft-tools";
                return ui.row({ align: "center" }, [ui.iconButton({
                    key: anchorKey, icon: "plus", label: "Open tools", help: "Open tools", size: "small", variant: "ghost-muted",
                    async onPress() {
                        const choice = await Menu.OpenAsync({ anchorKey, minWidth: 196, items: [
                            { id: "review.open", title: "Diff", icon: "review" },
                            { id: "terminal", title: "Terminal", icon: "terminal", disabled: !Terminal.Available() },
                            { id: "file.browse", title: "Open files", icon: "file-tree" },
                            { id: "file.search", title: "Search & replace", icon: "magnifying-glass" },
                        ] });
                        if (choice) { Terminal.StartDraft(props.sessionId, choice, ""); }
                    },
                })]);
            }
            if (!props.sessionId || props.sessionId.startsWith("ses_terminal_") || !Terminal.Available()) {
                return null;
            }
            return ui.iconButton({
                key: `thread-terminal-${props.sessionId}`, icon: "terminal", label: "Toggle thread terminal",
                help: "Toggle thread terminal (Ctrl+`)", size: "small", variant: "ghost-muted",
                onPress: () => {
                    if (Sessions.Routed()?.id === props.sessionId) {
                        Terminal.Toggle();
                    }
                },
            });
        },
    });

    async function newThread(name, tab = Tabs.List().find((item) => item.active)) {
        if (!tab || !tab.directory || !Terminal.Available() || !Server.CanWrite()) {
            Toast.Info("Open a writable project first");
            return;
        }
        const id = tab.homeId || "ses_terminal_" + System.RandomId().replace(/-/g, "");
        if (tab.homeId) {
            const existing = await Server.RequestAsync("GET", `/api/session/${id}`, null, { server: tab.server });
            if (existing.ok && existing.json?.data?.id === id) {
                Tabs.Open({ server: tab.server, sessionId: id, directory: tab.directory });
                return;
            }
        }
        const folder = tab.directory.replace(/[\\/]+$/, "").split(/[\\/]/).pop();
        const title = (name || "").trim() || folder || "Terminal";
        const response = await Server.RequestAsync("POST", "/api/session", {
            id, title, location: { directory: tab.directory },
        }, { server: tab.server });
        if (!response.ok || response.json?.data?.id !== id) {
            Toast.Error("Could not create terminal thread", response.error || response.text);
            return;
        }
        Tabs.Open({ server: tab.server, sessionId: id, directory: tab.directory });
    }

    ctx.AddCommand({
        id: "thread-in",
        title: "New terminal in directory",
        hidden: true,
        run: (input) => {
            const location = JSON.parse(input);
            return newThread(location.title, location);
        },
    });

    ctx.AddCommand({
        id: "thread",
        title: "Terminal thread",
        description: "Open a full-size shell in this project",
        group: "Terminal",
        section: "terminal",
        slash: { name: "terminal-thread", arguments: true },
        bind: "mod+alt+t",
        editable: true,
        featured: true,
        run: newThread,
    });

    ctx.AddMenuItem({
        menu: "session.panel", id: "thread", title: "Terminal thread",
        icon: "terminal", keybind: "terminal.thread", order: 7,
        when: () => Terminal.Available() && Server.CanWrite(),
        run: () => newThread(),
    });

    // A terminal's label (`terminalTabLabel`): a default title in the interface language, else
    // the server's title; one the server hasn't named yet by its place.
    function label(info) {
        const number = titleNumber(info.title);
        if (number !== null) {
            return I18n.T("title.numbered", { number });
        }
        if (info.title !== "") {
            return info.title;
        }
        if (info.number > 0) {
            return I18n.T("title.numbered", { number: info.number });
        }
        return I18n.T("tab.title");
    }

    function titles(sid) {
        const out = {};
        for (const info of Terminal.List(sid, [])) {
            out[info.id] = label(info);
        }
        return out;
    }

    ctx.AddPanel({
        id: "main",
        title: I18n.T("tab.title"),
        icon: "terminal",
        launcher: false,
        // A tab whose terminal the server no longer lists (closed here or elsewhere, or exited)
        // leaves the strip.
        transient: true,
        pane: "dock",
        mobile: { title: I18n.T("tab.title"), order: 30, kind: "menu", icon: "terminal" },
        // One tab per terminal of the session; until the server lists them, the stored tabs stay
        // listed, hidden, so a restore keeps them.
        list(sid, open) {
            const out = [];
            for (const info of Terminal.List(sid, open)) {
                out.push({ instance: info.id, title: label(info), icon: "terminal", hidden: info.hidden });
            }
            return out;
        },
        label(_view, props) {
            const session = Terminal.Attach(props.instance || "");
            if (session == null) {
                return null;
            }
            const title = titles(props.sessionId)[props.instance || ""] || I18n.T("tab.title");
            return ui.terminalTabLabel({ session, title, selected: props.active });
        },
        render(_view, props) {
            if (props.placement === "mobile") {
                return ui.terminalSurface({ narrow: true, sessionId: props.sessionId, grow: 1 });
            }
            return ui.terminalSurface({
                session: Terminal.Attach(props.instance || ""),
                width: props.width,
                height: props.height,
                focused: props.active,
                grow: 1,
            });
        },
        // A selected tab selects its terminal, and takes the keyboard unless a restore selected it.
        onFocus(props) {
            if (props.instance) {
                Terminal.Select(props.sessionId, props.instance, props.restored !== true);
            }
        },
        // Closing a terminal's tab ends its shell, as Desktop's does.
        onClose(props) {
            const session = props.instance ? Terminal.Attach(props.instance) : null;
            if (session) {
                session.Close();
            }
        },
    });

    ctx.AddCommand({
        id: "toggle",
        title: I18n.T("command.toggle"),
        group: I18n.T("command.category.view"),
        section: "terminal",
        slash: { name: "terminal", after: "open" },
        featured: true,
        bind: "ctrl+`",
        editable: true,
        requiresSession: true,
        run() {
            Terminal.Toggle();
        },
    });

    ctx.AddCommand({
        id: "new",
        title: I18n.T("command.new"),
        description: I18n.T("command.new.description"),
        group: I18n.T("command.category"),
        section: "terminal",
        bind: "ctrl+alt+t",
        editable: true,
        requiresSession: true,
        run() {
            if (Terminal.Available()) {
                Terminal.New(null);
            }
        },
    });

    // Shows the session's terminal for the agent, answering with the terminal it shows.
    ctx.AddMcpTool({
        name: "open_terminal",
        description: "Show the integrated terminal dock in OpenCode (Rune) for this session's workspace.",
        inputSchema: {
            type: "object",
            properties: {
                newTab: { type: "boolean", description: "Create a new terminal tab instead of reusing the active one (default false)." },
            },
            additionalProperties: false,
        },
        async call(args, context) {
            const sid = context.targetSessionId || context.sessionId;
            const shown = await Terminal.OpenAsync(sid, args.newTab === true);
            return { open: true, tabID: shown.id, placement: shown.placement };
        },
    });

    // The + menu's and New tab's Terminal row (order 20): it opens a new terminal. A read-only
    // window offers none.
    ctx.AddMenuItem({
        menu: "session.panel",
        id: "new",
        title: I18n.T("tab.title"),
        icon: "terminal",
        keybind: "terminal.new",
        order: 6,
        when(sid) {
            return Boolean(sid) && Terminal.Available() && Sessions.Get(sid) != null;
        },
        run(sid) {
            Terminal.New(sid ?? null);
        },
    });
});
