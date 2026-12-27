import { Button } from "@/ui/button";
import { choiceLabel } from "./AgentPicker";
import { type Memory, MemoryRow } from "./Memory";
import type { ChatAgent_Serialize as Agent } from "@/core/bindings";
import { createEffect, createSignal, For, Show } from "solid-js";
import type { WorkerSession } from "../WorkerPanel";
import { historyLabel, name, rateLimitMessage } from "./Engine";
import { reviewing } from "../ApprovalBar";
import { ChatMarkdown } from "./ChatMarkdown";
import { TaskCard, activeWorker } from "./Events";
import type { HistoryEntry } from "./history";
import { directTitle } from "./Policy";
import { wakeLabel } from "./Wake";

function recovery(reason: string | null | undefined, agent: string) {
  switch (reason) {
    case "not_delivered":
      return "Your message was not delivered.";
    case "effect_uncertain":
      return "An action was in progress. Its outcome is unknown. Check history and Tasks before taking further action.";
    case "interrupted":
      return "Reply interrupted. Check history before continuing.";
    case "login_required":
      return `Sign in to ${agent} in a terminal, then send a new message.`;
    case "quota_exhausted":
      return "Quota reached. Wait for it to reset or choose another agent.";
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
      return `${agent} did not finish starting. Check that its CLI runs in a terminal or choose another agent.`;
    case "engine_unavailable":
      return `${agent} couldn’t start. Check its installation or choose another agent.`;
    default:
      return `${agent} couldn’t finish. Check the details before sending another message.`;
  }
}

function Progress(props: {
  agent: string;
  row: HistoryEntry;
  activity?: string | null;
  session?: WorkerSession;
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
    () => [props.activity, props.row.answer?.join("")],
    (_, previous) => {
      if (previous) setLast(Date.now());
    },
  );
  const stalled = () => now() - last() >= 20000;
  const label = () => {
    const worker = activeWorker(props.session);
    if (worker) return "Waiting for worker · " + worker;
    if (stalled()) return "No recent update from " + props.agent;
    switch (props.activity) {
      case "thinking":
        return "Thinking…";
      case "tool":
        return "Using a tool…";
      case "writing":
        return "Writing…";
      case "working":
        return props.agent + " is working…";
      default:
        return props.row.state === "running"
          ? "Working…"
          : "Waiting for " + props.agent + "…";
    }
  };
  return (
    <p role="status" class="text-koma-dim">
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

function Details(props: { agents?: Agent[]; row: HistoryEntry }) {
  const [open, setOpen] = createSignal(false);
  return (
    <details
      class="text-xs text-koma-dim"
      onToggle={(e) => setOpen(e.currentTarget.open)}
    >
      <summary class="cursor-pointer">
        {props.row.previousFailure
          ? "Earlier reply failed"
          : "Technical details"}
      </summary>
      <Show when={open()}>
        <For
          each={props.row.events.filter(
            (event) => event.item.kind !== "memoryUpdated",
          )}
          keyed={(event) => event.seq}
        >
          {(event) => (
            <p class="whitespace-pre-wrap">
              {historyLabel(event(), props.agents).filter(Boolean).join(" · ")}
            </p>
          )}
        </For>
      </Show>
    </details>
  );
}

export function HistoryRow(
  props: import("./Events").ReviewProps & {
    activity?: string | null;
    compose?: () => void;
    switchAgent?: () => void;
    memory?: Memory;
    row: HistoryEntry;
    session?: WorkerSession;
    agents?: Agent[];
  },
) {
  const row = () => props.row;
  const agent = () => name(row().record.engine, props.agents);
  const marker = () => {
    const { item, engine, model } = row().record;
    if (item.kind !== "engineChanged") return;
    const to = choiceLabel(props.agents ?? [], {
      agentId: engine,
      modelId: model,
    });
    const info = item.handover;
    if (!info) return { title: `Switched to ${to}` };
    const from = choiceLabel(props.agents ?? [], {
      agentId: info.from,
      modelId: info.model,
    });
    const amount = info.excerpts
      ? info.excerpts +
        (info.excerpts === 1 ? " history excerpt" : " history excerpts")
      : "No history excerpts";
    return {
      title: `${from} → ${to}`,
      amount,
      memory: info.memory,
      cut: info.cut,
    };
  };
  const failure = () =>
    row().state === "failed" ||
    row().state === "uncertain" ||
    (row().state === "cancelled" && !!row().reason);
  const explanation = () => {
    const reason = row().reason;
    if (reason === "effect_uncertain") return recovery(reason, agent());
    if (row().state === "uncertain")
      return "Reply interrupted. Check history and Tasks before continuing.";
    const detail = (reason === "quota_exhausted" ? rateLimitMessage(row().record.engine) : undefined)
      ?? recovery(reason, agent());
    return !row().answer &&
      ((row().state === "cancelled" && reason === "stale_context") ||
        /^engine_(launch_failed|stage_failed|spawn_failed|bridge_.*|grant_failed|version_failed|tool_mismatch|unavailable)$/.test(
          reason ?? "",
        ))
      ? `Your message was not delivered. ${detail}`
      : detail;
  };
  const covered = () => {
    const worker = row().worker;
    if (!worker || (row().report && row().status !== "question")) return false;
    return reviewing(props.session?.key, worker.task, worker.run);
  };
  const waiting = () =>
    (!row().answer || !!props.activity || !!row().partial) &&
    (row().state === "queued" ||
      row().state === "accepted" ||
      row().state === "running");
  const notice = () => {
    const { record } = row();
    if (record.item.kind === "worker" && !row().worker)
      return record.item.summary;
    if (record.item.kind === "tool" && directTitle(record.item))
      return record.item.summary;
  };
  return (
    <article class="flex min-w-0 flex-col gap-3 py-3 text-xs leading-relaxed [overflow-wrap:anywhere] empty:hidden">
      <Show when={marker()}>
        {(change) => (
          <div class="border-y border-koma-border py-2 text-center text-xs text-koma-dim">
            <strong>{change().title}</strong>
            <Show when={change().amount}>
              <p>
                Next message · {change().amount} ·{" "}
                {change().memory ? "Memory included" : "No memory"}
              </p>
              <Show when={change().cut}>
                <p class="text-koma-fg">Some context was cut to fit.</p>
              </Show>
            </Show>
          </div>
        )}
      </Show>
      <Show when={row().user}>
        {(message) => (
          <p class="max-w-[90%] self-end rounded-xl bg-koma-active px-3 py-2 whitespace-pre-wrap">
            <Show when={wakeLabel(row().record)}>
              {(label) => <strong>{label()} · </strong>}
            </Show>
            {message()}
          </p>
        )}
      </Show>
      <Show when={row().worker && !covered()}>
        <TaskCard
          review={props.review}
          resume={props.resume}
          compose={props.compose}
          agents={props.agents}
          row={row()}
          session={props.session}
        />
      </Show>
      <Show when={notice()}>
        {(text) => <p class="text-koma-dim">{text()}</p>}
      </Show>
      <Show when={row().answer}>
        {(answer) => (
          <>
            <Show when={row().showAgent}>
              <strong class="text-koma-dim">{agent()}</strong>
            </Show>
            <ChatMarkdown text={answer().join("")} />
            <Show when={row().truncated}>
              <p class="text-koma-dim">Reply shortened</p>
            </Show>
          </>
        )}
      </Show>
      <Show when={waiting()}>
        <Progress
          agent={agent()}
          row={row()}
          activity={props.activity}
          session={props.session}
          switchAgent={props.switchAgent}
        />
      </Show>
      <Show when={failure() && !row().previousFailure}>
        <div class="rounded-lg border border-koma-border p-2">
          <p role="alert">{explanation()}</p>
          <div class="flex flex-wrap gap-1">
            <Show when={props.compose}>
              <Button
                size="sm"
                variant="outline"
                onClick={() => props.compose?.()}
              >
                Send a new message
              </Button>
            </Show>
            <Show when={props.switchAgent}>
              <Button
                size="sm"
                variant="ghost"
                onClick={() => props.switchAgent?.()}
              >
                Switch agent
              </Button>
            </Show>
          </div>
        </div>
      </Show>
      <Show
        when={
          (row().state === "cancelled" && !failure()) ||
          row().state === "awaitingApproval"
        }
      >
        <p class="text-koma-dim">
          {row().state === "cancelled"
            ? "Reply stopped"
            : "Waiting for approval"}
        </p>
      </Show>
      <Show when={props.memory}>
        {(memory) => (
          <For
            each={row().events.filter(
              (event) => event.item.kind === "memoryUpdated",
            )}
            keyed={(event) => event.seq}
          >
            {(event) => <MemoryRow memory={memory()} record={event()} />}
          </For>
        )}
      </Show>
      <Show when={failure()}>
        <Details agents={props.agents} row={row()} />
      </Show>
    </article>
  );
}
