const query = `query($owner:String!, $repo:String!, $number:Int!, $cursor:String) {
  viewer { login }
  repository(owner:$owner,name:$repo) { pullRequest(number:$number) {
    state headRefOid mergeable mergeStateStatus mergeCommit { oid }
    timelineItems(last:1,itemTypes:[REMOVED_FROM_MERGE_QUEUE_EVENT]) {
      nodes { ... on RemovedFromMergeQueueEvent { id reason createdAt } }
    }
    commits(last:1) { nodes { commit { statusCheckRollup { contexts(first:100,after:$cursor) {
      pageInfo { hasNextPage endCursor }
      nodes {
        ... on CheckRun { name status conclusion detailsUrl isRequired(pullRequestNumber:$number) }
        ... on StatusContext { context state targetUrl isRequired(pullRequestNumber:$number) }
      }
    } } } } }
    comments(last:100) { nodes { id author { login } body createdAt updatedAt } }
    reviews(last:100) { nodes { id author { login } body state submittedAt lastEditedAt commit { oid } } }
  } }
}`;

function status(value) {
    switch (value?.toLowerCase()) {
        case "success": case "neutral": case "skipped": return "passed";
        case "action_required": case "manual": case "waiting": return "approval";
        case "failed": case "failure": case "cancelled": case "canceled": case "error":
        case "timed_out": case "startup_failure": case "stale": return "failed";
        default: return "pending";
    }
}

async function github(request, review, since) {
    const [owner, repo] = review.project.split("/");
    const args = ["api", "--hostname", review.host, "graphql", "-f", `query=${query}`, "-f", `owner=${owner}`, "-f", `repo=${repo}`, "-F", `number=${review.number}`];
    const { data } = await request("gh", args);
    const pr = data.repository.pullRequest;
    const state = pr.state.toLowerCase();
    if (state !== "open") {
        return { state, commit: pr.mergeCommit?.oid };
    }
    const contexts = (item) => item.commits.nodes[0]?.commit.statusCheckRollup?.contexts;
    let page = contexts(pr);
    const checks = [];
    while (page) {
        for (const c of page.nodes) {
            checks.push({ name: c.name || c.context, required: c.isRequired, url: c.detailsUrl || c.targetUrl,
                status: status(c.conclusion || c.state || c.status) });
        }
        if (!page.pageInfo.hasNextPage) {
            break;
        }
        const next = await request("gh", [...args, "-f", `cursor=${page.pageInfo.endCursor}`]);
        const current = next.data.repository.pullRequest;
        if (current.headRefOid !== pr.headRefOid) {
            throw new Error("Head changed while reading checks");
        }
        page = contexts(current);
    }
    const after = encodeURIComponent(new Date(since - 1000).toISOString());
    const inline = await request("gh", ["api", "--hostname", review.host, "--paginate", "--slurp", `repos/${review.project}/pulls/${review.number}/comments?since=${after}&per_page=100`]);
    const remarks = [...pr.comments.nodes, ...pr.reviews.nodes.filter((r) => r.submittedAt)].map((r) => ({
        id: r.id, by: r.author?.login, body: r.body, state: r.state, head: r.commit?.oid,
        created: Date.parse(r.submittedAt || r.createdAt), at: Date.parse(r.lastEditedAt || r.submittedAt || r.updatedAt),
    }));
    for (const note of inline.flat()) {
        remarks.push({ id: note.node_id, by: note.user?.login, path: note.path, body: note.body, head: note.commit_id, at: Date.parse(note.updated_at) });
    }
    return { state, checks, remarks, head: pr.headRefOid, viewer: data.viewer.login, alwaysReports: true,
        conflict: pr.mergeable === "UNKNOWN" ? undefined : pr.mergeable === "CONFLICTING",
        rebase: pr.mergeStateStatus === "UNKNOWN" ? undefined : pr.mergeStateStatus === "BEHIND", removal: pr.timelineItems.nodes[0] };
}

async function gitlab(request, review, since) {
    const api = (path) => request("glab", ["api", "--hostname", review.host, path]);
    const base = `projects/${review.project.replace(/\//g, "%2F")}/merge_requests/${review.number}`;
    const mr = await api(base);
    if (mr.state !== "opened") {
        return { state: mr.state, commit: mr.merge_commit_sha };
    }
    const viewer = await api("user");
    const remarks = [];
    for (let page = 1; ; page++) {
        const notes = await api(`${base}/notes?order_by=updated_at&sort=desc&per_page=100&page=${page}`);
        for (const n of notes) {
            if (!n.system || /^(un)?approved this merge request/i.test(n.body)) {
                remarks.push({ id: n.id, by: n.author?.username, body: n.body, path: n.position?.new_path,
                    head: n.position?.head_sha, created: Date.parse(n.created_at), at: Date.parse(n.updated_at || n.created_at) });
            }
        }
        if (notes.length < 100 || Date.parse(notes[99].updated_at) < since) { break; }
    }
    const pipeline = mr.head_pipeline;
    const checks = pipeline && (!pipeline.sha || pipeline.sha === mr.sha || pipeline.ref?.endsWith("/merge"))
        ? [{ name: "Pipeline", status: status(pipeline.status), url: pipeline.web_url, required: true }] : [];
    const merge = mr.detailed_merge_status;
    const unknown = ["checking", "unchecked", "preparing"].includes(merge);
    return { head: mr.sha, state: "open", checks, remarks, viewer: viewer.username,
        conflict: unknown ? undefined : mr.has_conflicts || merge === "conflict", rebase: unknown ? undefined : merge === "need_rebase" };
}

async function pipeline(request, ref) {
    const github = ref.service === "GitHub";
    const path = github ? `repos/${ref.project}/actions/runs/${ref.number}`
        : `projects/${encodeURIComponent(ref.project)}/pipelines/${ref.number}`;
    const data = await request(github ? "gh" : "glab", ["api", "--hostname", ref.host, path]);
    const result = github && data.status === "completed" ? data.conclusion : data.status;
    if (!result || String(data.id) !== ref.number) { throw new Error("Incomplete pipeline snapshot"); }
    const pending = github ? data.status !== "completed"
        : !["success", "failed", "canceled", "skipped"].includes(result);
    return { state: pending ? "running" : "finished", result: result === "manual" ? "waiting" : result };
}

exports.read = (request, ref, since) => {
    if (ref.pipeline) { return pipeline(request, ref); }
    return ref.service === "GitHub" ? github(request, ref, since) : gitlab(request, ref, since);
};
