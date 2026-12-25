// tyller-kilo-notifications-v1
// Runs in Kilo's terminal interface: that process belongs to one Tyller pane,
// while its server may be shared by several.
import { spawn } from "node:child_process";

export default {
  id: "tyller.notifications",
  async tui(api) {
    const cli = process.env.TYLLER_CLI;
    if (!cli || !process.env.TYLLER_PANE_ID) return;

    const send = (event, session_id, extra) => {
      try {
        const child = spawn(cli, ["hook", "kilo", event], {
          stdio: ["pipe", "ignore", "ignore"],
          windowsHide: true,
        });
        child.on("error", () => {});
        child.stdin.on("error", () => {});
        child.stdin.end(JSON.stringify({ session_id, ...extra }));
      } catch {}
    };

    // The conversation behind a session: a subagent's session has a parent.
    // Undefined while the data of one of them has not arrived.
    const root = (id) => {
      let session = api.state.session.get(id);
      while (session?.parentID) session = api.state.session.get(session.parentID);
      return session?.id;
    };
    const shown = () => {
      const route = api.route.current;
      return route.name === "session" ? root(route.params.sessionID) : undefined;
    };

    // Turns that started before the terminal showed their session.
    const started = new Set();
    const failed = new Set();
    const begin = ({ properties: { sessionID: id } }) => {
      if (!started.has(id) || id !== shown()) return;
      started.delete(id);
      send("UserPromptSubmit", id);
    };
    api.event.on("session.turn.open", (event) => {
      const id = event.properties.sessionID;
      started.add(id);
      failed.delete(id);
      begin(event);
    });
    api.event.on("session.status", begin);
    api.event.on("message.part.updated", begin);
    api.event.on("session.error", ({ properties: { sessionID, error } }) => {
      if (sessionID && error?.name !== "MessageAbortedError") failed.add(sessionID);
    });
    api.event.on("permission.asked", ({ properties }) => {
      const current = shown();
      if (current && root(properties.sessionID) === current)
        send("Notification", current, {
          notification_type: "permission_prompt",
          message: "Kilo Code asks for permission",
        });
    });
    api.event.on("session.turn.close", (event) => {
      const { sessionID: id, reason } = event.properties;
      begin(event);
      started.delete(id);
      const error = failed.delete(id) || reason === "error";
      // Another turn of the same conversation follows at once.
      if (reason === "superseded" || id !== shown()) return;
      send(error ? "StopFailure" : "Stop", id, { aborted: reason === "interrupted" });
    });
  },
};
