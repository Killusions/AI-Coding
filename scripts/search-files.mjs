import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { lstatSync, mkdtempSync, readFileSync, realpathSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

const request = JSON.parse(readFileSync(0, "utf8"));
const { query, regex, sensitive, ignored } = request;
const pattern = regex ? query : query.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
const digest = text => createHash("sha256").update(text).digest("hex");
const git = args => spawnSync("/usr/bin/git", ["--no-optional-locks", ...args], { encoding: "utf8", maxBuffer: 32 * 1024 * 1024 });

function files() {
    const args = ["ls-files", "-z", "--cached", "--others", "--deduplicate"];
    if (!ignored) { args.push("--exclude-standard"); }
    let result = git(args);
    if (result.status !== 0 && /not a git repository/i.test(result.stderr)) {
        // A temporary index lets Git apply nested .gitignore rules in ordinary folders too.
        const dir = mkdtempSync(join(tmpdir(), "kac-search-"));
        try {
            if (git(["init", "--bare", "--quiet", dir]).status !== 0) { throw new Error("Cannot initialize file search"); }
            result = git([`--git-dir=${dir}`, `--work-tree=${process.cwd()}`, ...args]);
        } finally {
            rmSync(dir, { recursive: true });
        }
    }
    if (result.status !== 0) { throw new Error(result.stderr.trim() || "Could not list workspace files"); }
    return result.stdout.split("\0").filter(Boolean);
}

function search(re) {
    const hits = [];
    let skipped = 0;
    for (const path of files()) {
        if (path.split("/").includes(".git") || path.includes("\ufffd")) { continue; }
        let text;
        try {
            const stat = lstatSync(path);
            if (!stat.isFile() || realpathSync(path) !== resolve(path)) { continue; }
            if (stat.size > 1024 * 1024) { skipped++; continue; }
            text = readFileSync(path, "utf8");
        } catch {
            skipped++;
            continue;
        }
        if (/[\0\ufffd]/.test(text)) { continue; }
        let line = 1, cursor = 0, hash;
        for (const match of text.matchAll(re)) {
            if (hits.length === 500) { return { hits, truncated: true, skipped }; }
            const start = match.index;
            while (cursor < start) {
                if (text[cursor++] === "\n") { line++; }
            }
            hash ??= digest(text);
            const stop = start + match[0].length;
            const left = text.slice(Math.max(0, start - 80), start).split("\n").pop().trimStart();
            const right = text.slice(stop, stop + 96).split(/\r?\n/, 1)[0];
            const prefix = Array.from(left);
            const matched = Array.from(match[0].slice(0, 80).replace(/\r?\n/g, " ↵ "));
            const before = prefix.length > 24 ? `…${prefix.slice(-23).join("")}` : left;
            const focus = matched.length > 40 ? `${matched.slice(0, 39).join("")}…` : matched.join("");
            hits.push({ path, hash, start, stop, line, before, focus, after: right });
        }
    }
    return { hits, skipped };
}

// Only the host's workspace service writes files. Compute edits against its exact snapshot.
function replace(re, { text, hash, start, value }) {
    if (digest(text) !== hash) { throw new Error("File changed. Search again before replacing."); }
    if (start === undefined) {
        return { text: text.replace(re, regex ? value : () => value) };
    }
    const one = new RegExp(re.source, re.flags.replace("g", "y"));
    one.lastIndex = start;
    return { text: text.replace(one, regex ? value : () => value) };
}

try {
    const re = new RegExp(pattern, sensitive ? "gmu" : "gimu");
    console.log(JSON.stringify(request.edit ? replace(re, request.edit) : search(re)));
} catch (error) {
    console.log(JSON.stringify({ error: error instanceof SyntaxError ? "Invalid regex" : error.message }));
}
