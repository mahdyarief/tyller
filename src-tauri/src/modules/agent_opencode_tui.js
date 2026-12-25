// tyller-opencode-notifications-v1
// Runs in opencode's terminal interface: that process belongs to one Tyller
// pane, while opencode's server is shared by all of them.
import { spawn } from "node:child_process";

const HOOKS = {
  "session.execution.succeeded": "Stop",
  "session.execution.interrupted": "Stop",
  "session.execution.failed": "StopFailure",
  "permission.asked": "Notification",
};

export default {
  id: "tyller.notifications",
  setup(context) {
    const cli = process.env.TYLLER_CLI;
    if (!cli || !process.env.TYLLER_PANE_ID) return;

    const send = (event, session_id, extra) => {
      try {
        const child = spawn(cli, ["hook", "opencode", event], {
          stdio: ["pipe", "ignore", "ignore"],
          windowsHide: true,
        });
        child.on("error", () => {});
        child.stdin.on("error", () => {});
        child.stdin.end(JSON.stringify({ session_id, ...extra }));
      } catch {}
    };

    const { session } = context.data;
    // The conversation this terminal shows. A subagent's session has a parent
    // and is never reported; one whose data has not arrived is not known yet.
    const shown = () => {
      const route = context.ui.router.current();
      if (route?.type !== "session") return undefined;
      const root = session.get(session.root(route.sessionID));
      return root && !root.parentID ? root.id : undefined;
    };

    // Turns that started before the terminal showed their session.
    const started = new Set();
    return context.data.listen(({ details }) => {
      const id = details.data?.sessionID;
      if (!id) return;
      if (details.type === "session.execution.started") started.add(id);
      const hook = HOOKS[details.type];
      if (!hook && !started.has(id)) return;
      const current = shown();
      if (started.has(id) && id === current) {
        started.delete(id);
        send("UserPromptSubmit", id);
      }
      if (hook === "Notification") {
        if (current && session.root(id) === current)
          send(hook, current, {
            notification_type: "permission_prompt",
            message: "OpenCode asks for permission",
          });
      } else if (hook) {
        started.delete(id);
        if (id === current)
          send(hook, id, {
            aborted: details.type === "session.execution.interrupted",
          });
      }
    });
  },
};
