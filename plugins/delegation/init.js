const plugin = require("@opencode/plugin");
const ui = require("@opencode/ui");

module.exports = plugin.defineWindow((ctx) => {
    const Server = ctx.GetService("Server");
    const Sessions = ctx.GetService("Sessions");
    const Toast = ctx.GetService("Toast");
    const Tabs = ctx.GetService("Tabs");
    const Models = ctx.GetService("Models");
    const Composer = ctx.GetService("Composer");
    const Layout = ctx.GetService("Layout");

    async function delegate(parentID, args, kind = "child") {
        if (!Server.CanWrite() || !parentID || (kind === "child" && !args.task?.trim())) {
            throw new Error("Choose a writable thread and enter a task");
        }
        const parent = Sessions.Get(parentID);
        if (!parent?.directory) {
            throw new Error("Parent thread unavailable");
        }
        const options = { server: parent.serverId, directory: parent.directory };
        const body = { location: { directory: parent.directory }, title: args.title || args.task?.trim().slice(0, 70) || "New thread" };
        if (kind === "child") {
            body.parentID = parentID;
        }
        if (args.agent) {
            body.agent = args.agent;
        }
        const selected = Sessions.Routed()?.id === parentID ? Composer.Model() : undefined;
        const inherited = selected || parent;
        if (!args.model && inherited.providerId && inherited.modelId) {
            body.model = { providerID: inherited.providerId, id: inherited.modelId };
            const variant = args.variant || inherited.variant;
            if (variant) {
                body.model.variant = variant;
            }
        } else if (args.model) {
            const slash = args.model.indexOf("/");
            if (slash < 1 || slash === args.model.length - 1) {
                throw new Error("Use provider/model for the delegated model");
            }
            body.model = { providerID: args.model.slice(0, slash), id: args.model.slice(slash + 1) };
            if (args.variant) {
                body.model.variant = args.variant;
            }
        }
        if (kind === "independent") {
            const strategy = args.workspaceStrategy;
            if (args.scratch && strategy) { throw new Error("Choose either No project or a checkout"); }
            if (args.scratch) {
                const scratch = await Server.RequestAsync("POST", "/api/experimental/location/scratch", null, options);
                const directory = scratch.json?.data?.directory || scratch.json?.directory;
                if (!scratch.ok || !directory) { throw new Error("Cannot create scratch directory"); }
                body.location.directory = directory;
            } else if (parent.projectId && parent.projectId !== "global") {
                const preferred = strategy?.type === "worktree" && !strategy.baseRef && strategy.startFromOrigin === undefined
                    ? Sessions.WorktreeBase() : undefined;
                const location = await Server.RequestAsync("GET", "/api/location", null, options);
                const project = (location.json?.data || location.json)?.project;
                const root = project?.canonical || project?.directory;
                if (!location.ok || !root) { throw new Error("Could not resolve the project root"); }
                body.location.directory = root;
                if (strategy?.type === "worktree") {
                    let branch = strategy.baseRef || preferred;
                    if (!branch) {
                        const vcs = await Server.RequestAsync("GET", "/api/vcs", null, { ...options, directory: root });
                        const refs = (vcs.json?.data || vcs.json)?.branch;
                        branch = refs?.default || refs?.current;
                        if (!branch) { throw new Error("Select a base branch for the worktree"); }
                    }
                    if (!preferred && strategy.startFromOrigin !== false && !strategy.baseRef?.startsWith("origin/") && Server.IsLocal()) {
                        const process = ctx.GetService("Process");
                        const origin = await process.RunAsync({ program: "/usr/bin/git", cwd: root, args: ["remote", "get-url", "origin"], timeout: 5 });
                        if (origin.ok && (!strategy.baseRef || strategy.startFromOrigin)) { branch = `origin/${branch}`; }
                    }
                    const created = await Server.RequestAsync("POST", "/api/worktree", {
                        projectID: parent.projectId, from: root, branch,
                    }, options);
                    const directory = created.json?.data?.directory;
                    if (!created.ok || !directory) { throw new Error(created.error || "Cannot create worktree"); }
                    body.location.directory = directory;
                }
            } else if (strategy?.type === "worktree") {
                throw new Error("Choose a Git project for a worktree");
            }
            options.directory = body.location.directory;
        }
        const created = await Server.RequestAsync("POST", "/api/session", body, options);
        const id = created.json?.data?.id;
        if (!created.ok || !id) {
            throw new Error(created.error || created.text || "Cannot create thread");
        }
        if (args.task?.trim()) {
            const sent = await Server.RequestAsync("POST", `/api/session/${id}/prompt`, { text: args.task }, options);
            if (!sent.ok) {
                throw new Error(`Thread ${id} created, but the task failed: ${sent.error || sent.text}`);
            }
        }
        if (kind !== "child") {
            return { threadId: id, title: body.title, directory: body.location.directory, status: args.task?.trim() ? "starting" : "idle" };
        }
        return { sessionID: id, childThreadId: id, taskId: id, title: body.title };
    }

    function children(parent) {
        return Sessions.List({ server: parent.serverId }).filter((s) => s.parentId === parent.id);
    }

    const target = { type: "object", properties: {
        providerInstanceId: { type: "string", enum: ["opencode"] }, model: { type: "string" },
        options: { type: "object", properties: { variant: { type: "string" } } },
    } };
    ctx.AddMcpTool({
        name: "orchestrator_capabilities", description: "List available OpenCode models for delegation and thread launch.",
        inputSchema: { type: "object", properties: { search: { type: "string" } } },
        call(args) {
            const search = (args.search || "").toLowerCase();
            return { providerInstanceId: "opencode", models: Models.List()
                .filter((m) => `${m.providerId}/${m.modelId} ${m.name}`.toLowerCase().includes(search))
                .map((m) => ({ model: `${m.providerId}/${m.modelId}`, name: m.name })) };
        },
    });
    ctx.AddMcpTool({
        name: "t3_thread_launch", description: "Create an independent thread in this project, a new worktree or a new scratch directory. Omit message for an idle thread.",
        inputSchema: { type: "object", required: ["title"], additionalProperties: false, properties: {
            title: { type: "string" }, message: { type: "string" }, scratch: { type: "boolean" }, modelSelection: target,
            workspaceStrategy: { type: "object", required: ["type"], properties: {
                type: { type: "string", enum: ["root", "worktree"] }, baseRef: { type: "string" }, startFromOrigin: { type: "boolean" },
            } },
        } },
        call: (args, context) => delegate(context.sessionId, { ...args, task: args.message,
            model: args.modelSelection?.model, variant: args.modelSelection?.options?.variant }, "independent"),
    });
    ctx.AddMcpTool({
        name: "create_threads", description: "Start up to 20 independent OpenCode threads in this checkout.",
        inputSchema: { type: "object", required: ["threads"], additionalProperties: false, properties: {
            threads: { type: "array", minItems: 1, maxItems: 20, items: { type: "object", properties: {
                prompt: { type: "string" }, title: { type: "string" }, target,
            } } },
        } },
        async call(args, context) {
            const threads = [];
            for (const item of args.threads) {
                try {
                    threads.push(await delegate(context.sessionId, { title: item.title, task: item.prompt,
                        model: item.target?.model, variant: item.target?.options?.variant }, "checkout"));
                } catch (error) {
                    threads.push({ status: "failed", error: String(error) });
                }
            }
            return { threads };
        },
    });

    async function stop(child) {
        const result = await Server.RequestAsync("POST", `/api/session/${child.id}/interrupt?resume=true`, {}, { server: child.serverId });
        if (!result.ok) {
            throw new Error(result.error || "Cannot stop agent");
        }
    }

    ctx.AddPanel({
        id: "agents", title: "Agents", order: 8, icon: "outline-brain",
        render(view, props) {
            const parent = Sessions.Get(props.sessionId);
            if (!parent) {
                return null;
            }
            const list = children(parent);
            const working = list.filter((s) => s.busy).length;
            const rows = [
                ui.row({ align: "center", gap: 8 }, [
                    ui.icon("outline-brain", { size: 18, color: "icon-strong" }),
                    ui.text("Agents", { weight: "medium", size: 15 }),
                    ui.spacer(),
                    ui.text(`${working} working · ${list.length} total`, { size: 12, color: "text-muted" }),
                ]),
            ];
            if (parent.parentId) {
                rows.push(ui.button({ text: "Open parent thread", onPress: () => Tabs.Open({ server: parent.serverId, sessionId: parent.parentId }) }));
            }
            if (!list.length) {
                rows.push(ui.col({ gap: 6, py: 24, align: "center" }, [
                    ui.text("No agents yet", { weight: "medium" }),
                    ui.text("Delegated tasks will appear here.", { size: 12, color: "text-muted" }),
                ]));
            }
            for (const child of list) {
                const model = [child.modelId, child.variant].filter(Boolean).join(" · ");
                rows.push(ui.col({ key: child.id, gap: 6, pad: 12, radius: 8, border: "border-weak", borderWidth: 1, w: "full" }, [
                    ui.text(child.title || "Untitled thread", { wrap: true, weight: "medium" }),
                    ...(model ? [ui.text(model, { size: 12, color: "text-muted", wrap: true })] : []),
                    ui.row({ gap: 6, align: "center", wrap: true }, [
                        ui.text(child.busy ? "Working" : "Idle", { size: 12, color: child.busy ? "text-interactive" : "text-muted" }),
                        ui.spacer(),
                        ...(child.busy ? [ui.button({ text: "Stop", size: "small", variant: "ghost-muted", onPress: () => stop(child).catch((e) => Toast.Error("Stop failed", String(e))) })] : []),
                        ui.button({ text: "Open thread", size: "small", onPress: () => Tabs.Open({ server: child.serverId, sessionId: child.id }) }),
                    ]),
                ]));
            }
            return ui.col({ pad: 14, gap: 12, scrollY: true, h: "full", w: "full" }, rows);
        },
    });
    ctx.AddCommand({ id: "agents", title: "Show agents", group: "Session", requiresSession: true,
        bind: "mod+alt+a", editable: true, slash: { name: "agents" }, run: () => Layout.OpenPanel("agents") });
    ctx.AddMcpTool({
        name: "task_cancel", description: "Interrupt a direct child task of this thread.",
        inputSchema: { type: "object", properties: { taskId: { type: "string" } }, required: ["taskId"] },
        async call(args, context) {
            const child = Sessions.Get(args.taskId);
            if (!child || child.parentId !== context.sessionId || !Server.CanWrite()) {
                throw new Error("Child task not found");
            }
            await stop(child);
            return { taskId: child.id, interrupted: true };
        },
    });

    ctx.AddCommand({
        id: "delegate", title: "Delegate task", group: "Session", requiresSession: true,
        description: "/delegate [@provider/model#variant] task",
        slash: { name: "delegate", arguments: true },
        async run(input) {
            const text = (input || "").trim();
            const match = /^@([^\s#]+\/[^\s#]+)(?:#(\S+))?\s+/.exec(text);
            const task = match ? text.slice(match[0].length) : text;
            if (!task) {
                Toast.Info("Type /delegate followed by a task");
                return;
            }
            try {
                const child = await delegate(Sessions.Routed()?.id, {
                    task, model: match?.[1], variant: match?.[2],
                });
                Toast.Success("Delegated", child.title);
            } catch (error) {
                Toast.Error("Delegation failed", String(error));
            }
        },
    });
    ctx.AddMcpTool({
        name: "delegate_task",
        description: "Run a task in a child OpenCode session. Its final reply returns to this thread automatically.",
        inputSchema: {
            type: "object", required: ["task"], additionalProperties: false,
            properties: {
                task: { type: "string" }, title: { type: "string" }, agent: { type: "string" },
                model: { type: "string", description: "provider/model" }, variant: { type: "string" },
                target,
            },
        },
        call: (args, context) => delegate(context.sessionId, { ...args, model: args.target?.model || args.model, variant: args.target?.options?.variant || args.variant }),
    });
});
