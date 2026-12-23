import * as NodeChildProcess from "node:child_process";
import * as NodeEvents from "node:events";
import { existsSync } from "node:fs";
import { homedir } from "node:os";
import * as NodePath from "node:path";
import * as NodeReadline from "node:readline";
import * as NodeUtil from "node:util";

const actions = new Set([
  "click",
  "double_click",
  "right_click",
  "drag",
  "type_text",
  "press_key",
  "hotkey",
  "set_value",
  "scroll",
  "invoke_menu",
  "bring_to_front",
  "set_window_frame",
]);
const tools = new Set([
  ...actions,
  "list_apps",
  "list_windows",
  "launch_app",
  "get_window_state",
  "verify_state",
  "zoom",
  "run_steps",
]);
const allowed = new Set();
const thread = process.argv[2];
const helpers = NodePath.resolve(import.meta.dirname, "../Helpers");
const approval = NodePath.join(helpers, "computer-use-approval");

const excluded = [
  "target",
  "scope",
  "app",
  "window",
  "session",
  "from_zoom",
  "capture_id",
  "screenshot_out_file",
  "debug_image_out",
  "foreground_fallback",
];
const targeted = (args) =>
  args && typeof args === "object" && !Array.isArray(args) && !excluded.some((key) => key in args);

const execute = NodeUtil.promisify(NodeChildProcess.execFile);
const authorize = async ({ name, arguments: args = {} }, signal) => {
  if (!tools.has(name) || !targeted(args) || !thread) {
    return false;
  }
  if (name === "list_apps") {
    return Object.keys(args).length === 0;
  }
  if (name === "launch_app") {
    if (Object.keys(args).length !== 1 || typeof args.bundle_id !== "string" || !args.bundle_id) {
      return false;
    }
  } else if (!Number.isSafeInteger(args.pid) || args.pid <= 0) {
    return false;
  }
  if (
    name === "run_steps" &&
    (!Array.isArray(args.steps) ||
      !args.steps.every(
        (step) =>
          actions.has(step?.tool) &&
          Object.keys(step).every((key) => key === "tool" || key === "args") &&
          targeted(step.args) &&
          (step.args.pid === undefined || step.args.pid === args.pid),
      ) ||
      (args.observe !== undefined &&
        (!targeted(args.observe) || Object.keys(args.observe).length > 0)))
  ) {
    return false;
  }
  const result = execute(approval, [], { signal, encoding: "utf8" });
  result.child.stdin.end(
    JSON.stringify({
      thread,
      pid: args.pid,
      bundle: name === "launch_app" ? args.bundle_id : undefined,
      allowed: [...allowed],
    }),
  );
  const response = await result.catch(() => undefined);
  if (!response || signal.aborted) {
    return false;
  }
  allowed.add(JSON.parse(response.stdout));
  return true;
};

const bundled = NodePath.join(helpers, "cua-driver");
const driver = NodeChildProcess.spawn(
  existsSync(bundled) ? bundled : NodePath.join(homedir(), ".local/bin/cua-driver"),
  ["mcp", "--direct", "--embedded"],
  {
    stdio: ["pipe", "pipe", "inherit"],
  },
);
const send = (message) => process.stdout.write(`${JSON.stringify(message)}\n`);
const input = NodeReadline.createInterface({ input: process.stdin });
const pending = new Map();
let approvals = Promise.resolve();
input.on("line", (line) => {
  const message = JSON.parse(line);
  if (message.method === "notifications/cancelled") {
    pending.get(message.params?.requestId)?.abort();
  }
  if (message.method === "tools/call") {
    const controller = new AbortController();
    pending.set(message.id, controller);
    approvals = approvals.then(async () => {
      const { signal } = controller;
      const approved =
        !signal.aborted &&
        message.id != null &&
        message.params &&
        (await authorize(message.params, signal).catch(() => false));
      pending.delete(message.id);
      if (signal.aborted) {
        return;
      }
      if (approved) {
        driver.stdin.write(`${JSON.stringify(message)}\n`);
        return;
      }
      send({
        jsonrpc: "2.0",
        id: message.id,
        result: {
          isError: true,
          content: [
            {
              type: "text",
              text: "App access denied or unsupported target. Requires a single app PID or launch_app with bundle_id only.",
            },
          ],
        },
      });
    });
    return;
  } else if (
    ![
      "initialize",
      "notifications/initialized",
      "notifications/cancelled",
      "ping",
      "tools/list",
    ].includes(message.method)
  ) {
    if (message.id !== undefined) {
      send({
        jsonrpc: "2.0",
        id: message.id,
        error: { code: -32601, message: "Method not available" },
      });
    }
    return;
  }
  driver.stdin.write(`${JSON.stringify(message)}\n`);
});
input.once("close", () => {
  for (const controller of pending.values()) {
    controller.abort();
  }
  driver.stdin.end();
});
driver.once("exit", (code) => {
  process.stdin.destroy();
  process.exitCode = code ?? 1;
});

for await (const line of NodeReadline.createInterface({ input: driver.stdout })) {
  const message = JSON.parse(line);
  if (message.result?.protocolVersion && message.result.serverInfo) {
    message.result.capabilities = { tools: {} };
    message.result.instructions = "Computer use is available via the computer-use MCP tools.";
  } else if (Array.isArray(message.result?.tools)) {
    message.result.tools = message.result.tools.filter(({ name }) => tools.has(name));
    for (const tool of message.result.tools) {
      for (const key of excluded) {
        delete tool.inputSchema.properties[key];
      }
      if (tool.name === "launch_app") {
        tool.inputSchema = {
          type: "object",
          properties: { bundle_id: { type: "string" } },
          required: ["bundle_id"],
          additionalProperties: false,
        };
      } else if (tool.name !== "list_apps") {
        tool.inputSchema.required = [...new Set([...(tool.inputSchema.required ?? []), "pid"])];
      }
    }
  }
  if (!send(message)) {
    await NodeEvents.once(process.stdout, "drain");
  }
}
