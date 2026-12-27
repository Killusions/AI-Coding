const plugin = require("@opencode/plugin");

const maxHtml = 512000;
const pageRules = "Use self-contained HTML with inline styles and scripts and data URLs for images. Use fluid width, no page background or outer card, and no viewport-relative heights. Theme variables: --background, --foreground, --muted, --muted-foreground, --card, --border, --primary, --accent, --ring, --chart-1 through --chart-6, --radius, --font-sans, --font-mono.";
const sourceSchema = {
    html: { type: "string", minLength: 1, maxLength: maxHtml },
    path: { type: "string", description: "Path to an HTML file inside the current workspace" },
};
const exactlyOneSource = [{ required: ["html"] }, { required: ["path"] }];

const css = `
:root{color-scheme:light dark;--background:#fff;--foreground:#18181b;--muted:#f4f4f5;--muted-foreground:#52525b;--card:#fafafa;--border:#d4d4d8;--primary:#18181b;--primary-foreground:#fff;--accent:#176e61;--ring:#3178c6;--chart-1:#176e61;--chart-2:#ad5700;--chart-3:#7441ac;--chart-4:#b52e59;--chart-5:#4268ad;--chart-6:#497f1b;--radius:6px;--font-sans:system-ui,sans-serif;--font-mono:ui-monospace,monospace}
@media(prefers-color-scheme:dark){:root{--background:#171717;--foreground:#ededed;--muted:#262626;--muted-foreground:#a1a1aa;--card:#202020;--border:#3f3f46;--primary:#eee;--primary-foreground:#171717;--accent:#5eead4;--ring:#73a7ed;--chart-1:#5eead4;--chart-2:#fbbf24;--chart-3:#c4b5fd;--chart-4:#f9a8d4;--chart-5:#93c5fd;--chart-6:#bef264}}
html,body{margin:0;background:transparent!important}body{box-sizing:border-box;padding:8px;color:var(--foreground);font:14px/1.5 var(--font-sans)}
code,kbd,pre{font-family:var(--font-mono)}:focus-visible{outline:2px solid var(--ring);outline-offset:-2px}
`;
const bridge = `
const consoleMessages = [];
for (const level of ["log", "info", "warn", "error"]) {
    const log = console[level];
    console[level] = (...args) => {
        if (consoleMessages.length < 24) consoleMessages.push({ level, text: args.map(String).join(" ").slice(0, 512) });
        log.apply(console, args);
    };
}
addEventListener("error", event => console.error(event.message));
addEventListener("unhandledrejection", event => console.error(event.reason));
window.inlinePreview = () => ({ contentHeight: Math.ceil(document.body.getBoundingClientRect().height), consoleMessages });
addEventListener("message", event => {
    if (event.source === parent && event.data?.method === "ui/notifications/host-context-changed") {
        document.documentElement.style.colorScheme = event.data.params.theme;
    }
});
addEventListener("DOMContentLoaded", () => {
    if (parent === window) return;
    let height;
    const resize = () => {
        const next = inlinePreview().contentHeight;
        if (height === next) return;
        height = next;
        parent.postMessage({ jsonrpc: "2.0", method: "ui/notifications/size-changed", params: { height } }, "*");
    };
    new ResizeObserver(resize).observe(document.body);
    resize();
});
`;
const policy = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; media-src data: blob:; connect-src 'none'; frame-src 'none'; base-uri 'none'; form-action 'none'";

function documentHtml(html, appearance) {
    const theme = appearance ? `:root{color-scheme:${appearance}}` : "";
    return `<!doctype html><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta http-equiv="Content-Security-Policy" content="${policy}"><meta name="referrer" content="no-referrer"><style>${css}${theme}</style><script>${bridge}</script>${html}`;
}

module.exports = plugin.defineWindow((ctx) => {
    const embeds = ctx.GetService("Embeds");
    const workspace = ctx.GetService("Workspace");
    const sessions = ctx.GetService("Sessions");
    const server = ctx.GetService("Server");
    const store = ctx.GetService("Store").SessionValue("pages", []);
    const system = ctx.GetService("System");

    async function page(args, context, appearance) {
        const hasHtml = typeof args.html === "string";
        const hasPath = typeof args.path === "string";
        if (hasHtml === hasPath) throw new Error("Pass exactly one of html or path");
        const caller = sessions.Get(context.sessionId);
        if (!caller || !server.IsLocal() || !embeds.Available()) {
            throw new Error("Inline visuals need a local session and the embedded renderer");
        }
        let html = args.html;
        if (hasPath) {
            const routed = sessions.Routed();
            if (routed?.id !== caller.id || !/\.html?$/i.test(args.path)) {
                throw new Error("Pass inline HTML or an HTML file within the open session's workspace");
            }
            const result = await workspace.ReadFileAsync(args.path);
            html = result.text;
        }
        if (typeof html !== "string" || !html.trim() || html.length > maxHtml) {
            throw new Error("Pass a non-empty HTML document under 512 KB");
        }
        return documentHtml(html, appearance);
    }

    ctx.AddMcpTool({
        name: "html_preview",
        description: `Check a page before html_render or html_update. Returns a PNG to inspect, its contentHeight, and console output. ${pageRules}`,
        inputSchema: { type: "object", oneOf: exactlyOneSource, properties: { ...sourceSchema,
            width: { type: "integer", minimum: 240, maximum: 1600 }, appearance: { enum: ["dark", "light"] } } },
        async call(args, context) {
            const width = Math.min(1600, Math.max(240, args.width ?? 728));
            const appearance = args.appearance === "light" ? "light" : "dark";
            const html = await page(args, context, appearance);
            const view = await embeds.CreateAsync({ html, title: "Preview HTML", width, height: 640 });
            try {
                // Allow the host's 10-second injection deadline to report CDP failures.
                for (let i = 0; ; i++) {
                    const state = embeds.State(view);
                    if (state.status === "ready") break;
                    if (["error", "unavailable", "closed"].includes(state.status)) throw new Error(state.error || "Embedded renderer unavailable");
                    if (i >= 210) throw new Error(`HTML preview host stopped responding during ${state.status}`);
                    await task.wait(0.1);
                }
                const metrics = await embeds.EvalAsync(view, "window.inlinePreview?.()");
                if (!metrics) throw new Error("HTML preview loaded but the measurement script did not run");
                const image = await embeds.CapturePngAsync(view);
                if (!image) throw new Error("HTML preview measured successfully but PNG capture failed");
                return { text: JSON.stringify({ width, capturedHeight: 640, ...metrics }), image, mimeType: "image/png" };
            } finally {
                embeds.Close(view);
            }
        },
    });

    function save(sid, pages) {
        while (pages.length > 1 && JSON.stringify(pages).length > 2 * 1024 * 1024) { pages.shift(); }
        store.Set(sid, pages);
    }

    ctx.AddMcpTool({
        name: "html_update",
        description: `Replace a previous inline visual in this session using its html_render attachmentId. Preview the replacement first. Reloads the page and resets its controls. ${pageRules}`,
        inputSchema: { type: "object", oneOf: exactlyOneSource, required: ["attachmentId"], properties: {
            ...sourceSchema, attachmentId: { type: "string", minLength: 1, maxLength: 128 } } },
        async call(args, context) {
            const sid = context.sessionId;
            const document = await page(args, context);
            const pages = [...store.Get(sid)];
            const index = pages.findIndex(item => item.id === args.attachmentId);
            if (index < 0) { throw new Error("Inline visual not found in this session"); }
            // The original tool input identifies the timeline row, even after a restart.
            const [original] = pages.splice(index, 1);
            pages.push({ ...original, document, updated: true });
            save(sid, pages);
            return { attachmentId: original.id, message: "Updated in place. Do not render a second copy." };
        },
    });

    ctx.AddMcpTool({
        name: "html_render",
        description: `Show a finished interactive chart, diagram or mockup inline above the final reply. Use the height from html_preview and do not repeat what the visual shows. ${pageRules}`,
        inputSchema: { type: "object", oneOf: exactlyOneSource, required: ["title", "height"], properties: { ...sourceSchema,
            title: { type: "string", minLength: 1, maxLength: 200 }, height: { type: "integer", minimum: 80, maximum: 2000 } } },
        async call(args, context) {
            const title = typeof args.title === "string" ? args.title.trim() : "";
            if (!title || title.length > 200 || !Number.isInteger(args.height) || args.height < 80 || args.height > 2000) {
                throw new Error("Provide a title and an initial height from 80 to 2000 pixels");
            }
            const document = await page(args, context);
            const sid = context.sessionId;
            const existing = store.Get(sid);
            const source = args.path ? { path: args.path } : { html: args.html };
            const same = existing.find((item) => item.title === title && item.height === args.height && item.html === source.html
                && item.path === source.path);
            if (same && same.document !== document) {
                throw new Error(`Use html_update with attachmentId ${same.id} to change this visual, or choose a different title`);
            }
            if (same) return { htmlRender: { attachmentId: same.id, title, height: args.height } };
            const id = system.RandomId();
            const pages = [...existing, { id, title, height: args.height, ...source, document }].slice(-16);
            save(sid, pages);
            return { htmlRender: { attachmentId: id, title, height: args.height }, message: "Shown inline. Reply only with what the page does not already say." };
        },
    });
});
