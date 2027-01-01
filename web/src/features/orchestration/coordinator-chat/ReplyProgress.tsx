import { Button } from "@/ui/button";
import { createEffect, createSignal, Show } from "solid-js";
import type { HistoryEntry } from "./history";
import { action } from "./steps";

export function recovery(reason: string | null | undefined, agent: string) {
  switch (reason) {
    case "The model could not process the attached images.":
    case "The model does not accept images.":
    case "An attached image is missing or damaged.":
      return reason;
    case "handover_uncertain":
      return "Delivery is unknown. The preview won’t be reused. Check history before continuing with current notes.";
    case "handover_expired":
      return "The approved context changed. Your message was not sent. Review the current settings before sending again.";
    case "not_delivered":
      return "Your message was not delivered.";
    case "effect_uncertain":
      return "An action was in progress. Its outcome is unknown. Commands may already have run. Check history and Tasks before taking further action.";
    case "network_unavailable":
      return "Check your connection.";
    case "image_unavailable":
      return "An attachment is missing or damaged. Continue without images or send them again.";
    case "interrupted":
      return "Reply interrupted. Check history before continuing.";
    case "login_required":
      return `Sign in to ${agent} in a terminal, then send a new message.`;
    case "quota_exhausted":
      return "Quota reached. Wait for it to reset or choose another agent.";
    case "effort_reset":
      return "The agent refused this thinking level, so it is back to Default. Send your message again.";
    case "model_unavailable":
      return "Model unavailable. Choose the CLI default or another model.";
    case "stale_context":
      return "Settings changed. Check the agent and send a new message.";
    case "incomplete_reply":
      return "The agent stopped after a progress update. No result was returned. For file checks, ask for a worker.";
    case "engine_operation_denied":
      return "An action was blocked. Review permissions before continuing.";
    case "engine_version_failed":
      return `Unsupported ${agent} version. Check the installation or choose another agent.`;
    case "engine_grant_failed":
      return "Agent access was denied. Check Space permissions.";
    case "engine_stage_failed":
      return "Couldn’t prepare the working folder. Check storage and permissions.";
    case "engine_bridge_missing":
    case "engine_bridge_spawn":
    case "engine_bridge_failed":
      return "Couldn’t connect to the local tools. Restart Tyller.";
    case "engine_spawn_failed":
      return "Couldn’t start the agent. Check that Python 3 is installed.";
    case "engine_code_host_failed":
      return `${agent} couldn’t start its tools. Check its installation.`;
    case "engine_tool_mismatch":
      return "Agent commands are incompatible. Install matching versions of Tyller and tyller-cli, then restart.";
    case "engine_launch_failed":
    case "engine_startup_failed":
      return `${agent} could not start or returned an incompatible response. Check that its CLI runs in a terminal or choose another agent.`;
    case "engine_unavailable":
      return `${agent} couldn’t start. Check its installation or choose another agent.`;
    default:
      return `${agent} couldn’t finish. Check the details before sending another message.`;
  }
}

// The last stop decides the wording: as the current state, then as the cause
// once the reply ran again. An old host stored no reason for its time limit.
export function stopped(row: HistoryEntry, agent: string) {
  const stop = row.events
    .filter(
      ({ item }) =>
        item.kind === "turn" &&
        item.state === "uncertain" &&
        item.reason !== "image_unavailable",
    )
    .at(-1);
  const reason = stop?.item.kind === "turn" ? stop.item.reason : null;
  if (reason === "engine_silent")
    return [
      `${agent} was silent for 30 minutes, so Tyller stopped this reply.`,
      `${agent} was silent for 30 minutes`,
    ];
  if (reason === "engine_exit")
    return [`${agent} closed during this reply.`, `${agent} closed`];
  if (reason === "restart" || stop?.source === "restart")
    return ["Tyller restarted during this reply.", "Tyller restarted"];
  return ["This reply stopped before it finished.", "an interruption"];
}

export function Progress(props: {
  agent: string;
  row: HistoryEntry;
  activity?: string | null;
  activityAt?: number | null;
  switchAgent?: () => void;
}) {
  const [now, setNow] = createSignal(Date.now());
  createEffect(
    () => props.row.started,
    (started) => {
      if (!started) return;
      const timer = setInterval(() => setNow(Date.now()), 1000);
      return () => clearInterval(timer);
    },
  );
  const seconds = () =>
    props.row.started ? Math.floor((now() - props.row.started) / 1000) : 0;
  const [last, setLast] = createSignal(Date.now());
  createEffect(
    () => [props.activity, props.activityAt, props.row.answer?.join("")],
    (_, previous) => {
      if (previous) setLast(Date.now());
    },
  );
  const stalled = () => now() - last() >= 20000;
  const label = () => {
    if (props.row.state === "queued") return "Queued";
    if (props.activity?.startsWith("tool:"))
      return `${action(props.activity.slice(5))}…`;
    if (stalled()) return `No recent update from ${props.agent}`;
    switch (props.activity) {
      case "thinking":
        return "Thinking…";
      case "tool":
        return "Using a tool…";
      case "writing":
        return "Writing…";
      case "working":
        return `${props.agent} is working…`;
      default:
        return props.row.state === "running"
          ? "Working…"
          : `Waiting for ${props.agent}…`;
    }
  };
  return (
    <p role="status" aria-live="off" class="text-koma-dim">
      {label()}
      <Show when={seconds() >= 3}> · {seconds()}s</Show>
      <Show when={stalled() && props.switchAgent}>
        <Button size="sm" variant="ghost" onClick={() => props.switchAgent?.()}>
          Switch agent
        </Button>
      </Show>
    </p>
  );
}
