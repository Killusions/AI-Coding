// Only associate an open review from the checkout's own origin and head.
exports.lookup = async (Process, request, directory, hosts) => {
    async function git(args) {
        const result = await Process.RunAsync({ program: "/usr/bin/git", cwd: directory, args, timeout: 5 });
        return result.ok ? result.stdout.trim() : "";
    }
    const branch = await git(["symbolic-ref", "--short", "HEAD"]);
    if (!branch || /^(main|master|develop|dev|trunk)$/.test(branch)) {
        return undefined;
    }
    const origin = await git(["remote", "get-url", "origin"]);
    const match = /^(?:https:\/\/|ssh:\/\/git@|git@)([\w.-]+)[:/]([\w.-]+(?:\/[\w.-]+)+?)(?:\.git)?\/?$/.exec(origin);
    if (!match || match[2].split("/").some((part) => part.startsWith("-") || part === "." || part === "..")) {
        return undefined;
    }
    const [, host, project] = match;
    const base = `https://${host}/${project}`;
    if (hosts[host] === "GitHub") {
        const prs = await request("gh", ["pr", "list", "--repo", `${host}/${project}`, "--state", "open", "--head", branch,
            "--json", "number,headRefName,isCrossRepository"]);
        const pr = prs.find((item) => !item.isCrossRepository && item.headRefName === branch);
        return pr ? `${base}/pull/${pr.number}` : undefined;
    }
    if (hosts[host] !== "GitLab") { return undefined; }
    const path = `projects/${project.replace(/\//g, "%2F")}/merge_requests?state=opened&source_branch=${encodeURIComponent(branch)}`;
    const mrs = await request("glab", ["api", "--hostname", host, path]);
    const mr = mrs.find((item) => item.source_project_id === item.target_project_id && item.source_branch === branch);
    return mr ? `${base}/-/merge_requests/${mr.iid}` : undefined;
};
