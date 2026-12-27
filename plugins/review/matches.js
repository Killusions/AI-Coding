// Each row has its own source coordinates. A match can never cross a folded gap.
exports.collect = async (env, request, current) => {
    const { doc, query, regex, sensitive, entire, edit } = request;
    const pattern = regex ? query : query.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    const re = new RegExp(pattern, sensitive ? "gu" : "giu");
    const raw = entire ? undefined : doc.SearchRows();
    if (!entire && !raw) { throw new Error("Diff unavailable or too large"); }
    const files = entire ? doc.Files().filter(file => file.status !== "deleted").map(file => [file.path, []]) : JSON.parse(raw);
    const hits = [];
    let size = 0;
    function scan(path, line, removed, text) {
        re.lastIndex = 0;
        let match;
        while ((match = re.exec(text))) {
            const start = match.index, end = start + match[0].length;
            if (hits.length >= 10000) { throw new Error("Too many matches. Refine your search."); }
            hits.push({ path, line, removed, text, start, end });
            if (start === end) { re.lastIndex += text.codePointAt(start) > 65535 ? 2 : 1; }
        }
    }
    for (const [path, rows] of files) {
        if (!entire) {
            for (const [line, removed, text] of rows) { scan(path, line, removed, text); }
            continue;
        }
        if (!current()) { return []; }
        const read = path === edit.path ? { text: env.editor.Text() } : await env.Workspace.ReadFileAsync(path);
        if (!current()) { return []; }
        const text = read.text;
        if (typeof text !== "string") {
            if (read.error?.includes("not valid UTF-8")) { continue; }
            throw new Error(`Cannot read ${path}`);
        }
        if (/[\0\ufffd]/.test(text)) { continue; }
        size += text.length;
        if (size > 8388608) { throw new Error("Files too large for full search"); }
        const lines = text.split(/\r?\n/);
        for (let i = 0; i < lines.length; i++) { scan(path, i + 1, false, lines[i]); }
    }
    return hits;
};

exports.replace = async (env, request, hits, current) => {
    const { doc, edit, regex, query, sensitive, value } = request;
    const check = () => {
        if (!current() || !env.controller.canReplace(edit)) { throw new Error("Diff changed. Search again."); }
    };
    const files = new Map();
    for (const hit of hits) {
        if (hit.removed) { continue; }
        if (!files.has(hit.path)) { files.set(hit.path, []); }
        files.get(hit.path).push(hit);
    }
    const plan = [];
    let total = 0;
    for (const [path, matches] of files) {
        check();
        if (/^(?:[\\/]|[a-z]:)/i.test(path) || path.split(/[\\/]/).includes("..")) { throw new Error("Invalid file path"); }
        const original = (await env.Workspace.ReadFileAsync(path)).text;
        if (typeof original !== "string" || /[\0\ufffd]/.test(original) || (path === edit.path && original !== edit.original)) {
            throw new Error(`Cannot safely edit ${path}`);
        }
        const lines = original.split("\n");
        let offset = 0, cursor = 0, output = "";
        let n = 1;
        const re = regex ? new RegExp(query, sensitive ? "gu" : "giu") : undefined;
        for (const hit of matches) {
            if (lines[hit.line - 1]?.replace(/\r$/, "") !== hit.text) { throw new Error(`${path} changed. Refresh the diff.`); }
            while (n < hit.line) {
                offset += lines[n - 1].length + 1;
                n++;
            }
            const start = offset + hit.start;
            if (start < cursor) { throw new Error("Overlapping matches"); }
            let replacement = value;
            if (regex) {
                re.lastIndex = hit.start;
                const match = re.exec(hit.text);
                replacement = value.replace(/\$(\$|&|\d{1,2})/g, (token, key) => {
                    if (key === "$") { return "$"; }
                    const index = key === "&" ? 0 : Number(key);
                    return index < match.length ? match[index] || "" : token;
                });
            }
            if (output.length + start - cursor + replacement.length > 1048576) { throw new Error("Replacement too large"); }
            output += original.slice(cursor, start) + replacement;
            cursor = offset + hit.end;
        }
        output += original.slice(cursor);
        total += original.length + output.length;
        if (total > 16777216) { throw new Error("Replacement too large"); }
        plan.push({ path, original, output });
    }
    let written = 0;
    try {
        for (const { path, original, output } of plan) {
            check();
            const read = await env.Workspace.ReadFileAsync(path);
            check();
            if (read.text !== original) { throw new Error(`${path} changed. Refresh the diff.`); }
            const result = await env.Workspace.WriteFileAsync(path, output);
            if (!result.ok) { throw new Error(result.error || `Cannot write ${path}`); }
            written++;
            if (edit.path === path && env.edit === edit && env.editor.Text() === original) {
                edit.original = edit.text = output;
                env.editor.SetText(output);
            }
        }
    } catch (error) {
        throw new Error(`${error} · ${written} files written`);
    } finally {
        if (written) { doc.Retry(); }
    }
};
