import { type Memory, MemoryRow } from "./Memory";
import type { ChatAgent_Serialize as Agent } from "@/core/bindings";
import { createEffect, createSignal, For, Show } from "solid-js";
import type { WorkerSession } from "../WorkerPanel";
import { historyLabel, name } from "./Engine";
import { reviewing } from "../ApprovalBar";
import { TaskCard } from "./Events";
import { type HistoryEntry, turnStatus } from "./history";
import { directTitle } from "./Policy";
import { wakeLabel } from "./Wake";

function recovery(reason: string | null | undefined, agent: string) {
  switch (reason) {
    case "login_required":
      return `Sign in to ${agent} in a terminal, then send a new message.`;
    case "quota_exhausted":
      return "Quota reached. Wait for it to reset or choose another agent.";
    case "model_unavailable":
      return "Model unavailable. Choose the CLI default or another model.";
    case "stale_context":
      return "Settings changed. Check the agent and send a new message.";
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

function Progress(props: { agent: string; row: HistoryEntry }) {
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
  return (
    <p role="status" class="text-koma-dim">
      {props.row.state === "running"
        ? "Working…"
        : `Waiting for ${props.agent}…`}
      <Show when={seconds() > 0}> · {seconds()}s</Show>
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
        <For each={props.row.events.filter(event => event.item.kind !== "memoryUpdated")} keyed={(event) => event.seq}>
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

// Keep untrusted replies as text. Only decorate complete single-backtick spans.
function Answer(props: { text: string }) {
  const parts = () => props.text.split(/(?<!`)`([^`\n]+)`(?!`)/);
  return (
    <p class="w-full min-w-0 max-w-full whitespace-pre-wrap [overflow-wrap:anywhere]">
      <For each={parts()} keyed={false}>
        {(part, index) => index % 2
          ? <code class="rounded bg-koma-active px-1 whitespace-pre-wrap [overflow-wrap:anywhere]">{part()}</code>
          : <span>{part()}</span>}
      </For>
    </p>
  );
}

export function HistoryRow(props: {
  memory?: Memory;
  row: HistoryEntry;
  session?: WorkerSession;
  agents?: Agent[];
}) {
  const row = () => props.row;
  const agent = () => name(row().record.engine, props.agents);
  const covered = () => {
    const worker = row().worker;
    if (!worker || (row().report && row().status !== "question")) return false;
    return reviewing(props.session?.key, worker.task, worker.run);
  };
  const waiting = () =>
    !row().answer &&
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
    <article class="flex min-w-0 flex-col gap-3 py-3 text-sm leading-relaxed [overflow-wrap:anywhere] empty:hidden">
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
        <TaskCard agents={props.agents} row={row()} session={props.session} />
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
            <Answer text={answer().join("")} />
            <Show when={row().truncated}>
              <p class="text-koma-dim">Reply shortened</p>
            </Show>
          </>
        )}
      </Show>
      <Show when={waiting()}>
        <Progress agent={agent()} row={row()} />
      </Show>
      <Show when={row().state === "failed" && !row().previousFailure}>
        <p role="alert">{recovery(row().reason, agent())}</p>
      </Show>
      <Show when={row().state === "uncertain"}>
        <p role="alert">
          {turnStatus.uncertain}. Check history and tasks before trying again.
        </p>
      </Show>
      <Show
        when={row().state === "cancelled" || row().state === "awaitingApproval"}
      >
        <p class="text-koma-dim">
          {row().state === "cancelled"
            ? "Reply stopped"
            : "Waiting for approval"}
        </p>
      </Show>
      <Show when={props.memory}>{(memory) =>
        <For each={row().events.filter(event => event.item.kind === "memoryUpdated")} keyed={event => event.seq}>
          {(event) => <MemoryRow memory={memory()} record={event()} />}
        </For>
      }</Show>
      <Show when={row().state === "failed" || row().state === "uncertain"}>
        <Details agents={props.agents} row={row()} />
      </Show>
    </article>
  );
}
