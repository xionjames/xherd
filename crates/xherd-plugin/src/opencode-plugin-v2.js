// Written by xherd for this agent's worktree and replaced when the agent is
// prepared again; do not edit (R-005b). It reports the session to xherd with
// `xherd hook <event>` and allows the calls xherd's commands make, for
// opencode 2 (opencode 1 runs .opencode/plugin/xherd.js). # xherd
import { spawn } from "node:child_process";

const XHERD = __XHERD__;
// opencode 1's trigger name -> xherd hook event.
const EVENTS = __EVENTS__;
// Shell commands (opencode patterns) and folders xherd's commands read.
const COMMANDS = __COMMANDS__;
const READ_DIRS = __READ_DIRS__;

// One call at a time, in order: xherd numbers the reports as they arrive.
let chain = Promise.resolve();
function hook(trigger, payload) {
  const event = EVENTS[trigger];
  if (!event) return chain;
  chain = chain.then(
    () =>
      new Promise((done) => {
        try {
          const p = spawn(XHERD, ["hook", event], { stdio: ["pipe", "ignore", "ignore"] });
          p.on("error", () => done());
          p.on("exit", () => done());
          p.stdin.on("error", () => {});
          p.stdin.end(JSON.stringify(payload));
        } catch {
          done();
        }
      }),
  );
  return chain;
}

function wildcard(pattern, text) {
  const body = pattern.replace(/[.+^${}()|[\]\\?]/g, "\\$&");
  // A trailing " *" also matches the command without arguments.
  const re = body.endsWith(" *") ? body.slice(0, -2).replaceAll("*", ".*") + "( .*)?" : body.replaceAll("*", ".*");
  return new RegExp("^" + re + "$", "s").test(text);
}

export default {
  id: "xherd",
  async setup(ctx) {
    // The shared background service loads plugins too, without a job's
    // environment: only the process of a job reports.
    if (!process.env.XHERD_JOB_ID) return;
    const children = new Set();
    const mine = (id) => id && !children.has(id);
    const asking = new Set();
    hook("start", {});
    // A continued session (`--session`) takes no `--prompt`: xherd passes its
    // first prompt through the environment and it runs here, once.
    const first = process.env.XHERD_PROMPT;
    const session = process.env.XHERD_PROMPT_SESSION;
    if (first && session) {
      setTimeout(() => {
        const slash = first.match(/^\/(\S+)\s*([\s\S]*)$/);
        (slash
          ? ctx.session.command({ sessionID: session, command: slash[1], arguments: slash[2] })
          : ctx.session.prompt({ sessionID: session, text: first })
        ).catch(() => {});
      }, 0);
    }
    // What xherd's commands read and run needs no question (opencode 1 does
    // this in its `config` hook).
    await ctx.permission.hook("evaluate", (e) => {
      const every = (list) => e.resources.length > 0 && e.resources.every((r) => list.some((p) => wildcard(p, r)));
      if (e.action === "shell" && COMMANDS.length && every(COMMANDS)) e.effect = "allow";
      if (e.action === "external_directory" && READ_DIRS.length && every(READ_DIRS.map((d) => d + "/*"))) e.effect = "allow";
    });
    await ctx.session.hook("prompt", async (e) => {
      if (mine(e.sessionID)) await hook("chat.message", { session_id: e.sessionID, prompt: e.prompt.text });
    });
    const text = async (sessionID) => {
      try {
        const last = [...(await ctx.session.context({ sessionID }))].reverse().find((m) => m.type === "assistant");
        return (last?.content ?? []).filter((p) => p.type === "text").map((p) => p.text).join("\n");
      } catch {
        return "";
      }
    };
    const answered = async (id, sessionID) => {
      asking.delete(id);
      // The tool now runs (tests can take minutes) and nothing else reports
      // until it ends: say the agent is working again.
      if (!asking.size && mine(sessionID)) await hook("permission.replied", { session_id: sessionID, tool_name: "reply" });
    };
    (async () => {
      for await (const { type, data } of ctx.event.subscribe()) {
        try {
          switch (type) {
            case "session.created":
              if (data.parentID) children.add(data.sessionID);
              break;
            case "session.tool.success":
            case "session.tool.failed":
              if (mine(data.sessionID) && !asking.size) await hook("tool.execute.after", { session_id: data.sessionID, tool_name: "tool" });
              break;
            case "permission.asked":
            case "form.created":
              asking.add(data.id);
              // A subagent's prompt still waits for the user: report it, under
              // no session id (the agent's own session stays the one resumed).
              await hook(type === "form.created" ? "question.asked" : type, {
                session_id: mine(data.sessionID) ? data.sessionID : undefined,
                message: data.action ? `permission: ${data.action}` : "a question",
              });
              break;
            case "permission.replied":
            case "form.replied":
            case "form.cancelled":
              await answered(data.requestID ?? data.permissionID ?? data.formID ?? data.id, data.sessionID);
              break;
            case "session.execution.succeeded":
            case "session.execution.failed":
            case "session.execution.interrupted":
              if (mine(data.sessionID)) await hook("session.idle", { session_id: data.sessionID, message: await text(data.sessionID) });
              break;
          }
        } catch {}
      }
    })().catch(() => {});
  },
};
