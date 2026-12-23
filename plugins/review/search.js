const ui = require("@opencode/ui");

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

    function open(next, focus = true) {
        mode = next;
        status = "";
        refresh();
        const field = next === "line" ? line : next === "closed" ? editor : query;
        if (focus) { field.Focus(); }
        if (field !== editor) {
            field.SetSelectionUtf16(0, field.Text().length);
        }
    }
    function jump() {
        const n = Number(line.Text());
        const text = editor.Text();
        let start = 0;
        if (Number.isInteger(n) && n > 0 && n <= text.length + 1) {
            for (let i = 1; i < n; i++) {
                start = text.indexOf("\n", start) + 1;
                if (!start) {
                    break;
                }
            }
            if (start || n === 1) {
                editor.SetSelectionUtf16(start, start);
                env.edit.reveal = (env.edit.reveal || 0) + 1;
                open("closed");
                return;
            }
        }
        status = "Line out of range";
        refresh();
    }
    function search(action) {
        if (env.edit.phase !== "editing") {
            return;
        }
        if (!query.Text()) {
            status = "";
            refresh();
            return;
        }
        const text = editor.Text();
        const pattern = regex ? query.Text() : query.Text().replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
        const selection = editor.SelectionUtf16();
        let count = 0;
        let first, last, previous, next, selected;
        let re;
        try {
            re = new RegExp(pattern, sensitive ? "gmu" : "gimu");
            let match;
            while ((match = re.exec(text)) !== null) {
                const start = match.index;
                const stop = start + match[0].length;
                const item = { start, stop, index: ++count, match };
                first = first || item;
                last = item;
                if (stop <= selection.start && start < selection.start) {
                    previous = item;
                }
                if (start === selection.start && stop === selection.stop) {
                    selected = item;
                } else if (!next && start >= selection.stop) {
                    next = item;
                }
                if (start === stop) {
                    re.lastIndex = start + (text.codePointAt(start) > 65535 ? 2 : 1);
                }
            }
        } catch {
            status = "Invalid regex";
            refresh();
            return;
        }
        if (!count) {
            status = "No matches";
        } else if (action === "all") {
            const value = replacement.Text();
            re.lastIndex = 0;
            const result = text.replace(re, regex ? value : () => value);
            editor.SetSelectionUtf16(0, text.length);
            editor.Insert(result);
            env.edit.reveal = (env.edit.reveal || 0) + 1;
            env.applyCurrent();
            status = `Replaced ${count}`;
        } else if (action === "replace" && selected) {
            const value = replacement.Text();
            const match = selected.match;
            editor.Insert(regex ? value.replace(/\$(\$|&|\d{1,2})/g, (token, key) => {
                if (key === "$") {
                    return "$";
                }
                const index = key === "&" ? 0 : Number(key);
                return index < match.length ? match[index] || "" : token;
            }) : value);
            env.edit.reveal = (env.edit.reveal || 0) + 1;
            env.applyCurrent();
            search("next");
            return;
        } else {
            const hit = action === "first" ? first : action === "prev" ? previous || last : next || first;
            editor.SetSelectionUtf16(hit.start, hit.stop);
            env.edit.reveal = (env.edit.reveal || 0) + 1;
            status = `${hit.index} / ${count}`;
        }
        refresh();
    }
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
    const button = (key, text, onPress, active = false) => ui.button({ key: `search-${key}`, text, size: "small", variant: active ? "neutral" : "ghost-muted", onPress });
    const field = (editor, key, placeholder) => ui.field({ key: `search-${key}`, editor, placeholder, label: placeholder, size: "small", grow: 1, minW: 80, keys: ["Escape", "Shift+Enter"] });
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
        return [ui.row(row, [field(query, "query", "Find"), info,
            button("case", "Aa", () => { sensitive = !sensitive; search("first"); refresh(); }, sensitive),
            button("regex", ".*", () => { regex = !regex; search("first"); refresh(); }, regex),
            button("prev", "↑", () => search("prev")), button("next", "↓", () => search("next")), close]),
        ui.row(row, [field(replacement, "replacement", "Replace"), button("one", "Replace", () => search("replace")), button("all", "Replace all", () => search("all"))])];
    }
    return { open, render };
};
