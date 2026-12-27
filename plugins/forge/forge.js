function parseReviewUrl(url, hosts, pipeline = false) {
    if (typeof url !== "string" || url.split("/").some((part) => part === "." || part === "..")) {
        return undefined;
    }
    const github = (pipeline ? /^https:\/\/([\w.-]+)\/([\w.-]+\/[\w.-]+)\/actions\/runs\/([1-9]\d*)\/?$/
        : /^https:\/\/([\w.-]+)\/([\w.-]+\/[\w.-]+)\/pull\/(\d+)\/?$/).exec(url);
    if (github && hosts[github[1]] === "GitHub" && !github[2].startsWith("-")) {
        return { service: "GitHub", host: github[1], project: github[2], number: github[3], pipeline };
    }
    const gitlab = (pipeline ? /^https:\/\/([\w.-]+)\/([\w.-]+(?:\/[\w.-]+)+)\/-\/pipelines\/([1-9]\d*)\/?$/
        : /^https:\/\/([\w.-]+)\/([\w.-]+(?:\/[\w.-]+)+)\/-\/merge_requests\/(\d+)\/?$/).exec(url);
    if (gitlab && hosts[gitlab[1]] === "GitLab" && !gitlab[2].split("/").some((part) => part.startsWith("-"))) {
        return { service: "GitLab", host: gitlab[1], project: gitlab[2], number: gitlab[3], pipeline };
    }
    return undefined;
}

function parseLink(input, hosts) {
    const url = input.trim().split(/[?#]/)[0].replace(/\/$/, "");
    const issue = /\/issues\/\d+$/.test(url);
    const ref = parseReviewUrl(reviewUrl(url), hosts);
    if (!ref || !Number(ref.number)) {
        throw new Error("Use a full issue, PR or MR URL from a host in Settings > Source control");
    }
    const prefix = issue || ref.service === "GitHub" ? "#" : "!";
    return { url, issue, label: `${ref.project}${prefix}${ref.number}` };
}

function reviewUrl(url) {
    return url.replace(/\/-\/issues\/(\d+)$/, "/-/merge_requests/$1").replace(/\/issues\/(\d+)$/, "/pull/$1");
}

exports.register = function (ctx, app) {
    const Process = ctx.GetService("Process");
    const System = ctx.GetService("System");
    const Server = ctx.GetService("Server");
    const Store = ctx.GetService("Store");
    const Contracts = ctx.GetService("Contracts");
    const hosts = Store.Value("hosts", {}).Get();
    const parseReview = (url, pipeline) => parseReviewUrl(url, hosts, pipeline);
    const watchUrl = url => url.trim().split(/[?#]/)[0].replace(/\/$/, "");
    const Toast = ctx.GetService("Toast");
    const watches = Store.Value("watches", []);
    const links = Store.Value("links", []);
    const merge = Store.Value("settleOnMerge", true);
    const inactiveDays = Store.Value("inactiveDays", 0);
    const keepReviews = Store.Value("keepReviews", false);
    const Sessions = ctx.GetService("Sessions");
    const writable = () => app ? Sessions.LocalScope() : Server.IsLocal() && Server.CanWrite();
    const monitor = require("./watch");
    const snapshots = require("./snapshot");

    function link(sid, inputs, kind) {
        if (!sid || !writable() || !Sessions.Get(sid)) {
            throw new Error("Select a writable local thread");
        }
        const refs = inputs.map((input) => parseLink(input, hosts));
        if (!refs.length || refs.length > 32 || refs.some((r) => kind && r.issue !== (kind === "issue"))) {
            throw new Error("Check the link type and provide 1 to 32 URLs");
        }
        const list = links.Get().slice();
        const added = [];
        for (const ref of refs) {
            if (!list.some((l) => l.sid === sid && l.url === ref.url)) {
                list.push({ ...ref, sid, token: System.RandomId(), phase: "pending", linked: Date.now() });
                added.push(list[list.length - 1]);
            }
        }
        if (list.length > 512) {
            throw new Error("Unlink an older reference first");
        }
        links.Set(list);
        for (const item of added) {
            task.spawn(async () => {
                try { await updateLink(item); }
                catch { unavailable(item); }
            });
        }
        return { linked: refs.map((r) => r.url) };
    }

    async function updateLink(l) {
        const r = parseReview(reviewUrl(l.url));
        if (!r || !writable() || !Sessions.Get(l.sid)) {
            return;
        }
        const fields = "state,title,author,updatedAt,closedAt," + (l.issue ? "stateReason" :
            "mergedAt,additions,deletions,headRefName,baseRefName,isDraft,statusCheckRollup");
        const data = r.service === "GitHub"
            ? await request("gh", [l.issue ? "issue" : "pr", "view", r.number, "--repo", `${r.host}/${r.project}`, "--json", fields])
            : await request("glab", ["api", "--hostname", r.host, `projects/${r.project.replace(/\//g, "%2F")}/${l.issue ? "issues" : "merge_requests"}/${r.number}`]);
        const state = data.state === "opened" ? "open" : data.state.toLowerCase();
        const phase = state === "open" && (data.isDraft || data.draft) ? "draft" : state;
        const at = phase === "merged" ? data.mergedAt || data.merged_at : data.closedAt || data.closed_at;
        const head = data.headRefName || data.source_branch;
        const base = data.baseRefName || data.target_branch;
        const ci = l.issue ? undefined : r.service === "GitHub" ? githubChecks(data) : gitlabChecks(data);
        const detail = { phase, ci, at, reason: data.stateReason, title: data.title, branch: head && base ? `${head} → ${base}` : undefined,
            author: data.author?.login || data.author?.username, updated: data.updatedAt || data.updated_at,
            comments: data.user_notes_count, additions: data.additions, deletions: data.deletions };
        if (links.Get().some((item) => item.token === l.token && Object.keys(detail).some((key) => item[key] !== detail[key]))) {
            links.Set(links.Get().map((item) => item.token === l.token ? { ...item, ...detail } : item));
        }
    }

    function unavailable(item) {
        if (links.Get().some((l) => l.token === item.token && l.phase === item.phase && l.phase !== "unavailable")) {
            links.Set(links.Get().map((l) => l.token === item.token ? { ...l, phase: "unavailable", ci: undefined } : l));
        }
    }

    async function syncLinks() {
        const threads = new Set();
        const failed = new Set();
        for (const item of links.Get()) {
            if (!writable() || !Sessions.Get(item.sid)) {
                continue;
            }
            try {
                await updateLink(item);
                if (!item.issue) {
                    threads.add(item.sid);
                }
            } catch {
                unavailable(item);
                if (!item.issue) {
                    failed.add(item.sid);
                }
            }
        }
        for (const sid of threads) {
            const stack = links.Get().filter((l) => l.sid === sid && !l.issue
                && (!["merged", "closed"].includes(l.phase) || !(Date.parse(l.at) < l.linked)));
            if (failed.has(sid) || !stack.length || watches.Get().some((w) => w.sid === sid)
                || !stack.every((l) => ["closed", "merged"].includes(l.phase) && Number.isFinite(Date.parse(l.at)))) {
                continue;
            }
            const latest = stack.reduce((a, b) => Date.parse(b.at) > Date.parse(a.at) ? b : a);
            const at = Date.parse(latest.at);
            if (latest.phase === "closed" || merge.Get()) {
                Sessions.SettleReview(sid, String(at), "review");
            }
        }
        const days = inactiveDays.Get();
        if (![1, 3, 7, 14, 30].includes(days)) {
            return;
        }
        const cutoff = Date.now() - days * 86400000;
        const held = new Set(watches.Get().map((w) => w.sid));
        for (const link of links.Get()) {
            if (!link.issue && (keepReviews.Get() || ["unavailable", "pending"].includes(link.phase))) {
                held.add(link.sid);
            }
        }
        for (const thread of Sessions.List()) {
            if (thread.updated && thread.updated < cutoff && !held.has(thread.id) && !thread.parentId && !thread.id.startsWith("ses_terminal_")) {
                Sessions.SettleReview(thread.id, String(cutoff), "inactive");
            }
        }
    }

    function githubChecks(pr) {
        const results = (pr.statusCheckRollup || []).map((c) => c.conclusion || c.state || c.status);
        if (results.some((c) => ["FAILURE", "ERROR", "TIMED_OUT", "CANCELLED", "ACTION_REQUIRED"].includes(c))) {
            return "failed";
        }
        return !results.length ? "none" : results.every((c) => ["SUCCESS", "NEUTRAL", "SKIPPED"].includes(c)) ? "passed" : "pending";
    }

    function gitlabChecks(mr) {
        const result = mr.head_pipeline?.status || "none";
        if (result === "manual") { return "approval"; }
        return result === "success" ? "passed" : ["running", "created", "preparing", "waiting_for_resource", "scheduled"].includes(result) ? "pending" : result;
    }

    async function request(program, args) {
        const result = await Process.RunAsync({ program, args, timeout: 15 });
        if (!result.ok) {
            throw new Error(`${program} failed. Check the connection in Settings > Source control`);
        }
        return JSON.parse(result.stdout);
    }

    function replace(key, next) {
        const list = watches.Get().filter((w) => w.key !== key);
        if (next) {
            list.push(next);
        }
        watches.Set(list);
    }

    async function watch(sid, url, names, until, pipeline = false) {
        const session = sid && Sessions.Get(sid);
        if (!writable() || !session || session.parentId) {
            throw new Error("Select a writable local thread");
        }
        url = watchUrl(url);
        if (!parseReview(url, pipeline)) {
            throw new Error(pipeline ? "Use a GitHub Actions run or GitLab pipeline URL" : "Use a GitHub pull request or GitLab merge request URL");
        }
        const key = `${sid}:${url}`;
        if (watches.Get().length >= 32 && !watches.Get().some((w) => w.key === key)) {
            throw new Error("Stop an existing watch first (32 active)");
        }
        const old = watches.Get().find((w) => w.key === key);
        const mode = until || old?.until || "checks";
        if (!["checks", "merged"].includes(mode)) { throw new Error("Choose checks or merged"); }
        const reviewers = [...new Set((names ?? monitor.reviewers(old)).map(name => name.trim().replace(/^@/, "").toLowerCase()))];
        if (reviewers.length > 32 || reviewers.some(name => !/^[\w.-]+(?:\[bot\])?$/.test(name))) {
            throw new Error("Provide up to 32 reviewer usernames");
        }
        if (pipeline && (reviewers.length || mode !== "checks")) {
            throw new Error("Pipeline watches take only a URL");
        }
        if (!pipeline) { link(sid, [url], "review"); }
        if (!old || old.until !== mode || JSON.stringify(monitor.reviewers(old)) !== JSON.stringify(reviewers)) {
            const token = System.RandomId();
            const previous = old?.delivery && !old.delivery.next ? undefined : old;
            const reviewed = previous?.reviewed ?? (previous?.head && previous.reviewedHead === previous.head ? monitor.reviewers(previous) : []);
            replace(key, { ...(previous || { key, sid, url, phase: "starting", started: Date.now() }),
                pipeline, reviewers, reviewed: reviewed.filter(name => reviewers.includes(name)), until: mode, token });
            if (watchService.State() === "active") { watchService.Get().start(token); }
        }
        return { url, watching: true, until: mode, checks: true, comments: !pipeline, reviewers, reviewer: reviewers.length === 1 ? reviewers[0] : undefined };
    }

    const reading = new Set();
    async function check(token) {
        const w = watches.Get().find(item => item.token === token);
        if (!w || reading.has(w.key) || !writable()) { return; }
        const server = Sessions.Get(w.sid)?.serverId;
        const current = () => server && writable() && Sessions.Get(w.sid)?.serverId === server && watches.Get().some((item) => item.token === w.token);
        if (!server) { return; }
        reading.add(w.key);
        try {
            let report = w.delivery;
            if (!report) {
                try {
                    const snapshot = await snapshots.read(request, parseReview(w.url, w.pipeline), w.through || w.started);
                    report = monitor.step(w, snapshot, Date.now());
                } catch (error) {
                    if (!current()) { return; }
                    const failures = (w.failures || 0) + 1;
                    if (failures < 8) {
                        replace(w.key, { ...w, phase: "retrying", failures });
                        return;
                    }
                    report = { message: "Watch stopped after eight consecutive read failures. Check the host before restarting it." };
                }
                if (!current()) { return; }
                if (report.message) {
                    report.id = `msg_${System.RandomId()}`;
                    replace(w.key, { ...w, phase: "delivering", delivery: report });
                }
            }
            if (report.message) {
                const message = `${w.url}\n${report.message}`;
                const posted = await Server.RequestAsync("POST", `/api/session/${w.sid}/synthetic`, {
                    id: report.id, text: message, description: w.pipeline ? "Pipeline update" : "Review watch update", delivery: "queue", resume: true,
                }, { server });
                // A session switch during the POST must not queue an acknowledged update again.
                if (!watches.Get().some(item => item.token === token && item.delivery?.id === report.id)) { return; }
                if (!posted.ok) {
                    replace(w.key, { ...w, phase: "retrying", delivery: report });
                    return;
                }
            }
            if (!report.next || JSON.stringify(report.next) !== JSON.stringify(w)) {
                replace(w.key, report.next && { ...report.next, token: w.token, until: w.until, reviewers: monitor.reviewers(w) });
            }
        } catch {
            const pending = watches.Get().find(item => item.token === w.token);
            if (pending?.delivery) {
                replace(w.key, { ...pending, phase: "retrying" });
            }
        } finally {
            reading.delete(w.key);
        }
    }

    function pollWatches() {
        if (writable()) {
            for (const w of watches.Get()) {
                task.spawn(() => check(w.token));
            }
        }
        task.delay(30, pollWatches);
    }

    async function pollLinks() {
        try {
            if (writable()) {
                await syncLinks();
            }
        } finally {
            task.delay(120, pollLinks);
        }
    }
    if (app) {
        Contracts.Provide("forge", {
            start(token) {
                task.spawn(() => check(token));
            },
        });
        task.delay(1, pollWatches);
        task.delay(1, pollLinks);
        return;
    }
    const watchService = Contracts.Use("forge");
    const ui = require("@opencode/ui");
    const Theme = ctx.GetService("Theme");
    const I18n = ctx.GetService("I18n");
    function updatedAt(value) {
        const delta = (Date.parse(value) - Date.now()) / 60000;
        if (!Number.isFinite(delta)) { return ""; }
        if (Math.abs(delta) < 60) { return I18n.RelativeTime(Math.round(delta), "minute"); }
        if (Math.abs(delta) < 1440) { return I18n.RelativeTime(Math.round(delta / 60), "hour"); }
        return I18n.RelativeTime(Math.round(delta / 1440), "day");
    }
    function presentation(item) {
        const dark = Theme.IsDark();
        const violet = ui.hex(dark ? "#a78bfa" : "#7c3aed");
        const symbol = item.issue ? "circle-exclamation" : "branch";
        switch (item.phase) {
            case "open": return [symbol, ui.hex(dark ? "#34d399" : "#047857"), "Open"];
            case "merged": return ["branch-out", violet, "Merged"];
            case "closed":
                if (!item.issue) { return ["circle-x", "status-danger", "Closed"]; }
                if (["NOT_PLANNED", "DUPLICATE"].includes(item.reason)) { return ["circle-ban-sign", "text-muted", "Closed"]; }
                return ["circle-check", violet, "Completed"];
            case "draft": return [symbol, "text-muted", "Draft"];
            case "unavailable": return [symbol, "status-warning", "Unavailable"];
            default: return [symbol, "status-info", "Checking"];
        }
    }
    const ignored = Store.SessionValue("ignoredReview", "");
    function unlink(item) {
        if (!item.issue) {
            ignored.Set(item.sid, item.url);
            replace(`${item.sid}:${item.url}`, undefined);
        }
        links.Set(links.Get().filter((l) => l.token !== item.token));
    }
    let route;
    async function discover(token) {
        const session = Sessions.Routed();
        if (token !== route || !session?.directory || session.parentId
            || session.id.startsWith("ses_terminal_") || !Server.IsLocal() || !Server.CanWrite()) {
            return;
        }
        try {
            const url = await require("./branch").lookup(Process, request, session.directory, hosts);
            if (url && token === route && Sessions.Routed()?.id === session.id && ignored.Get(session.id) !== url
                && !links.Get().some((l) => l.sid === session.id && l.url === url)) {
                link(session.id, [url], "review");
            }
        } catch {
            // Unconfigured providers and offline checkouts retry on the next sweep.
        } finally {
            if (token === route) {
                task.delay(90, () => discover(token));
            }
        }
    }
    function routed() {
        const token = {};
        route = token;
        task.delay(2, () => discover(token));
    }
    Sessions.RoutedChanged.Connect(routed);
    routed();
    const accounts = Store.Memory("accounts", {});
    const Layout = ctx.GetService("Layout");
    const input = ctx.CreateEditor("");
    Sessions.RoutedChanged.Connect(() => input.SetText(""));
    const add = (sid) => {
        try {
            link(sid, input.Text().trim().split(/\s+/));
            input.SetText("");
        } catch (error) {
            Toast.Error("Cannot link item", String(error));
        }
    };
    ctx.AddPanel({ id: "linked-items", title: "Linked items", order: 9, icon: "link",
        render(view, props) {
            const sid = props.sessionId;
            if (!Server.IsLocal()) {
                return ui.text("Linked items are available for local threads.");
            }
            const items = links.Get().filter((l) => l.sid === sid);
            const rows = [];
            for (const issue of [true, false]) {
                const group = items.filter((l) => l.issue === issue);
                if (!group.length) {
                    continue;
                }
                rows.push(ui.text(issue ? "Issues" : "Pull and merge requests", { key: issue ? "issues" : "reviews", size: 12, color: "text-muted" }));
                for (const item of group) {
                    const active = watches.Get().find((w) => w.sid === sid && w.url === item.url);
                    const [symbol, color, state] = presentation(item);
                    const number = item.label.slice(item.label.search(/[#!]\d+$/));
                    const repo = item.label.slice(0, -number.length);
                    const meta = [item.author && `@${item.author}`, repo, item.branch].filter(Boolean).join("  ·  ");
                    const muted = { size: 12, color: "text-muted", noWrap: true };
                    rows.push(ui.row({ key: item.token, align: "center", gap: 6 }, [
                        ui.icon(symbol, { size: 16, color }),
                        ui.col({ grow: 1, minW: 0, gap: 2, role: "link", label: item.label, help: [item.title, item.url].filter(Boolean).join("\n"),
                            onPress: () => System.OpenExternal(item.url) }, [
                            ui.row({ w: "full", gap: 5, align: "center" }, [
                                ui.text(number, { color, weight: "medium", noWrap: true }),
                                ui.text(item.title || item.url.split("/")[2], { grow: 1, shrink: true, minW: 0, weight: "medium", noWrap: true, fadeOut: true }),
                                ...(item.comments > 0 ? [ui.icon("comment", { size: 12, color: "icon-weak" }), ui.text(String(item.comments), muted)] : []),
                                ui.text(state, { size: 12, weight: "medium", color }),
                            ]),
                            ui.row({ w: "full", gap: 5, align: "center" }, [
                                ui.text(meta, { ...muted, grow: 1, minW: 0, shrink: true, fadeOut: true }),
                                ...(item.additions != null ? [ui.text(`+${item.additions}`, { size: 12, color: "status-success" }),
                                    ui.text(`−${item.deletions}`, { size: 12, color: "status-danger" })] : []),
                                ui.text(updatedAt(item.updated), muted),
                            ]),
                        ]),
                        ui.button({ key: `unlink-${item.token}`, text: "×", help: "Unlink", size: "small", variant: "ghost-muted", disabled: !Server.CanWrite(),
                            onPress: () => unlink(item) }),
                    ]));
                    if (!issue && !["closed", "merged"].includes(item.phase)) {
                        const start = async (until) => {
                            try { await watch(sid, item.url, undefined, until); }
                            catch (error) { Toast.Error("Cannot watch review", String(error)); }
                        };
                        const ci = active?.phase.startsWith("CI ") ? active.phase.slice(3) : item.ci;
                        const ciColor = ci === "passed" ? "status-success" : ["failed", "canceled"].includes(ci) ? "status-danger" :
                            ["pending", "approval"].includes(ci) ? "status-warning" : "text-muted";
                        rows.push(ui.row({ key: `watch-${item.token}`, gap: 6, align: "center" }, [
                            ui.text(`CI ${ci || "unknown"}`, { size: 12, grow: 1, color: ciColor }),
                            ...(active ? [ui.text(active.phase.startsWith("CI ") ? "Watching" : `Watching · ${active.phase}`,
                                { size: 12, color: active.phase === "retrying" ? "status-warning" : "status-info" })] : []),
                            ...["checks", "merged"].map((mode) => ui.button({ key: `${mode}-${item.token}`, size: "small",
                                text: mode === "checks" ? "Checks" : "Until merge", variant: active?.until === mode ? "primary" : "ghost-muted",
                                disabled: !Server.CanWrite(), onPress: () => start(mode) })),
                            ...(active ? [ui.button({ key: `stop-${item.token}`, text: "Stop", size: "small", disabled: !Server.CanWrite(), onPress: () => replace(active.key, undefined) })] : []),
                        ]));
                    }
                }
            }
            rows.push(ui.row({ key: "link-form", gap: 6, align: "center" }, [
                ui.field({ key: "link-url", editor: input, grow: 1, minW: 0, label: "Issue, PR or MR URL", placeholder: "Paste issue, PR or MR URL", onSubmit: () => add(sid) }),
                ui.button({ key: "link-add", text: "Link", disabled: !Server.CanWrite(), onPress: () => add(sid) }),
            ]));
            return ui.col({ pad: 14, gap: 12, scrollY: true, h: "full", w: "full" }, rows);
        },
    });
    ctx.AddCommand({ id: "linked", title: "Show linked items", requiresSession: true, group: "Source control",
        slash: { name: "linked" }, run: () => Layout.OpenPanel("linked-items") });

    ctx.AddCommand({ id: "link", title: "Link issue, PR or MR", group: "Source control", requiresSession: true,
        slash: { name: "link", arguments: true }, run(input) {
            try {
                link(Sessions.Routed()?.id, (input || "").trim().split(/\s+/));
            } catch (error) {
                Toast.Error("Use /link URL [URL …]", String(error));
            }
        } });
    for (const name of ["link_issue", "link_pull_request", "link_pull_requests"]) {
        const many = name === "link_pull_requests";
        const issue = name === "link_issue";
        ctx.AddMcpTool({ name, description: issue ? "Link a GitHub or GitLab issue to this thread." : "Link a PR or MR to this thread. Include all URLs for a stack.",
            inputSchema: { type: "object", properties: many ? { urls: { type: "array", items: { type: "string" } } } : { url: { type: "string" } }, required: [many ? "urls" : "url"] },
            call: (args, context) => link(context.sessionId, many ? args.urls : [args.url], issue ? "issue" : "review") });
    }

    ctx.AddCommand({
        id: "watch", title: "Watch PR, MR or pipeline", group: "Source control", requiresSession: true,
        slash: { name: "watch", arguments: true },
        async run(input) {
            const [url, ...args] = (input || "").trim().split(/\s+/);
            const until = args.find((a) => a === "checks" || a === "merged");
            const reviewers = args.filter(a => a !== until);
            try {
                const pipeline = !!parseReview(watchUrl(url), true);
                await watch(Sessions.Routed()?.id, url, reviewers.length ? reviewers : undefined, until, pipeline);
            } catch (error) {
                Toast.Error("Use /watch URL [@reviewer …] [checks|merged]", String(error));
            }
        },
    });
    ctx.AddMcpTool({
        name: "watch_pull_request", description: "Watch a PR or MR. Checks, feedback, conflicts and closure wake this thread. Stops when CI passes and all named reviewers have responded on the current head. Use merged to wait for merge or closure. End your turn after calling.",
        inputSchema: { type: "object", properties: { url: { type: "string" }, reviewer: { type: "string" }, reviewers: { type: "array", items: { type: "string" } }, until: { type: "string", enum: ["checks", "merged"] } }, required: ["url"] },
        call: (args, context) => watch(context.sessionId, args.url, args.reviewers ?? (args.reviewer ? [args.reviewer] : undefined), args.until),
    });
    ctx.AddMcpTool({
        name: "watch_pipeline", description: "Watch a GitLab pipeline or GitHub Actions run by URL without a PR or MR. Completion wakes this thread and stops the watch. End your turn after calling.",
        inputSchema: { type: "object", properties: { url: { type: "string" } }, required: ["url"] },
        call: (args, context) => watch(context.sessionId, args.url, [], "checks", true),
    });
    for (const name of ["unwatch_pull_request", "unwatch_pipeline"]) {
        ctx.AddMcpTool({
            name, description: name === "unwatch_pipeline" ? "Stop watching a pipeline in this thread." : "Stop watching a PR or MR in this thread.",
            inputSchema: { type: "object", properties: { url: { type: "string" } }, required: ["url"] },
            call(args, context) {
                replace(`${context.sessionId}:${watchUrl(args.url)}`, null);
                return { watching: false };
            },
        });
    }
    ctx.AddSlot({
        at: "composer.toolbar", id: "linked-items", order: 12,
        render(_view, props) {
            const sid = props.sessionId;
            if (props.draft || !sid || !Server.IsLocal() || !links.Get().some(item => item.sid === sid)) {
                return null;
            }
            return ui.iconButton({
                key: `composer-links-${sid}`, icon: "link", label: "Linked items", help: "Linked items",
                size: "small", variant: "ghost-muted",
                onPress: () => Layout.OpenPanel("linked-items", { sessionId: sid, pane: "side", mode: "open" }),
            });
        },
    });
    ctx.AddSlot({
        at: "composer.before", id: "watches",
        render(view, props) {
            if (props.draft || !props.sessionId || !Server.IsLocal()) {
                return null;
            }
            const list = watches.Get().filter((w) => w.sid === props.sessionId);
            if (!list.length) { return null; }
            const rows = list.map((w) => {
                const r = parseReview(w.url, w.pipeline);
                const label = r ? `${r.project}${w.pipeline ? " · pipeline " : r.service === "GitHub" ? "#" : "!"}${r.number}` : "Host unavailable";
                const reviewers = monitor.reviewers(w);
                const pending = reviewers.filter(name => !w.reviewed?.includes(name));
                const progress = reviewers.length > 1 ? `${reviewers.length - pending.length}/${reviewers.length} reviewed`
                    : reviewers.length ? `@${reviewers[0]} ${pending.length ? "pending" : "reviewed"}` : w.pipeline ? "" : "Comments on";
                const color = w.phase === "CI passed" ? "status-success" : w.phase === "CI failed" ? "status-danger" :
                    ["retrying", "CI pending", "CI approval"].includes(w.phase) ? "status-warning" : "text-muted";
                return ui.row({ key: w.token, w: "full", gap: 6, px: 6, align: "center" }, [
                    ui.icon("eye", { size: 15, color: "status-info" }),
                    ui.text("Watching", { size: 12, weight: "medium" }),
                    ui.row({ grow: 1, minW: 0, role: "link", help: w.url, onPress: () => {
                        if (r) { System.OpenExternal(w.url); }
                    } }, [ui.text(label, { size: 12, color: "text-interactive", noWrap: true, fadeOut: true })]),
                    ui.text(progress, { size: 12, color: "text-muted", noWrap: true, fadeOut: true }),
                    ui.text(w.phase === "awaiting reviewer" ? "CI passed" : w.phase, { size: 12, color }),
                    ui.button({ key: `stop-watch-${w.token}`, text: "Stop", size: "small", help: `Stop watching ${label}`,
                        disabled: !Server.CanWrite(), onPress: () => {
                            if (watches.Get().some((entry) => entry.token === w.token)) { replace(w.key, undefined); }
                        } }),
                ]);
            });
            return ui.col({ w: "full", gap: 2, ...(rows.length > 3 ? { h: 80, scrollY: true } : {}) }, rows);
        },
    });
    const services = Object.keys(hosts).sort().map((host) => [
        `${hosts[host]} · ${host}`, hosts[host] === "GitHub" ? "gh" : "glab", ["api", "--hostname", host, "user"],
    ]);
    async function connect([title, program, args]) {
        if (accounts.Get()[title] === "Checking…") { return; }
        accounts.Set({ ...accounts.Get(), [title]: "Checking…" });
        let label;
        try {
            const profile = await request(program, args);
            label = `Connected as @${profile.login || profile.username}`;
        } catch {
            label = `Check network or sign in using ${program} auth login --hostname ${args[2]}`;
        }
        accounts.Set({ ...accounts.Get(), [title]: label });
    }
    ctx.AddSettingsPage({
        id: "connections", title: "Source control", description: "Uses your existing GitHub and GitLab CLI accounts. Open reviews in your browser.",
        render() {
            const rows = services.map((entry) => {
                const status = accounts.Get()[entry[0]];
                if (!status) { task.spawn(() => connect(entry)); }
                return ui.settingsRow({
                    id: entry[2][2], title: entry[0], description: status || "Checking…",
                }, ui.button({ text: "Check connection", onPress: () => task.spawn(() => connect(entry)) }));
            });
            if (!services.length) {
                rows.push(ui.settingsRow({ id: "hosts", title: "No hosts configured",
                    description: "Add host names mapped to GitHub or GitLab in forge-hosts.json in your app config folder, then restart." }));
            }
            rows.push(ui.settingsRow({ id: "merge", title: "Settle threads on merge", description: "Closed reviews also settle idle threads." },
                ui.switch({ label: "Settle on merge", checked: merge.Get(), onChange: (event) => merge.Set(event.checked) })));
            rows.push(ui.settingsRow({ id: "inactive", title: "Settle inactive threads" }, ui.button({ key: "inactive-days",
                text: inactiveDays.Get() ? `After ${inactiveDays.Get()} days` : "Off", async onPress() {
                    const selected = await ctx.GetService("Menu").OpenAsync({ anchorKey: "inactive-days", items: [0, 1, 3, 7, 14, 30].map((n) => ({
                        id: String(n), title: n ? `${n} day${n === 1 ? "" : "s"}` : "Off", checked: inactiveDays.Get() === n,
                    })) });
                    if (selected) {
                        inactiveDays.Set(Number(selected));
                    }
                } })));
            rows.push(ui.settingsRow({ id: "keep-reviews", title: "Exclude linked reviews from inactivity settling" },
                ui.switch({ label: "Keep threads with reviews", checked: keepReviews.Get(), onChange: (event) => keepReviews.Set(event.checked) })));
            for (const w of watches.Get()) {
                rows.push(ui.settingsRow({ id: w.token, title: w.url, description: w.phase },
                    ui.button({ text: "Stop watching", onPress: () => replace(w.key, null) })));
            }
            return ui.settingsList({ key: "connections", title: "Connections and watches" }, rows);
        },
    });
};
