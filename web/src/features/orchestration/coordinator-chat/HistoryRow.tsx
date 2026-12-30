import type { ChatAgent_Serialize as Agent } from "@/core/bindings";
import { Button } from "@/ui/button";
import { Disclosure } from "@/ui/disclosure";
import { createEffect, createMemo, createSignal, For, Loading, lazy, Show } from "solid-js";
import { reviewing } from "../ApprovalBar";
import type { WorkerSession } from "../WorkerPanel";
import { choiceLabel } from "./AgentPicker";
import { SentImages } from "./attachments/Photo";
import type { Scope } from "./attachments/transfer";
import { ChatProse } from "./ChatMarkdown";
import { Compactions } from "./ContextUsage";
import { kiloUnavailable, name, rateLimitMessage } from "./Engine";
import { TaskCard } from "./Events";
import { describe, type HistoryEntry } from "./history";
import { type Memory, MemoryRow } from "./Memory";
import { NextStep, type NextStepActions } from "./NextStep";
import { directTitle } from "./Policy";
import { AnswerActions, RepliedTo, type Reveal } from "./Reply";
import { ReplyStats, replyStats } from "./ReplyStats";
import { replyOf } from "./replyQuote";
import { StepsRow } from "./StepsRow";
import { action, failureLabel, groupedFailures, replySteps } from "./steps";
import { TrackedRequest } from "./TaskTracking";
import { wakeLabel, wakeText } from "./Wake";

const MindMapCard = lazy(() => import("./MindMapCard"));

export function recovery(reason: string | null | undefined, agent: string) {
  switch (reason) {
    case "The model could not process the attached images.":
    case "The model does not accept images.":
    case "An attached image is missing or damaged.":
      return reason;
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
function stopped(row: HistoryEntry, agent: string) {
  const stop = row.events.filter(({ item }) =>
    item.kind === "turn" && item.state === "uncertain" && item.reason !== "image_unavailable").at(-1);
  const reason = stop?.item.kind === "turn" ? stop.item.reason : null;
  if (reason === "engine_silent")
    return [`${agent} was silent for 30 minutes, so Tyller stopped this reply.`, `${agent} was silent for 30 minutes`];
  if (reason === "engine_exit") return [`${agent} closed during this reply.`, `${agent} closed`];
  if (reason === "restart" || stop?.source === "restart")
    return ["Tyller restarted during this reply.", "Tyller restarted"];
  return ["This reply stopped before it finished.", "an interruption"];
}

function Progress(props: {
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
    if (props.activity?.startsWith("tool:")) return action(props.activity.slice(5)) + "…";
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

const clock = new Intl.DateTimeFormat(undefined, { hour: "2-digit", minute: "2-digit" });

function Details(props: { row: HistoryEntry; memory?: Memory }) {
  const [open, setOpen] = createSignal(false);
  const notes = () => props.row.events.filter(e => e.item.kind === "memoryUpdated");
  const diagnostic = () => ["failed", "uncertain"].includes(props.row.state ?? "")
    ? [props.row.state, props.row.reason].filter(Boolean).join(" · ")
    : "";
  const summary = () => {
    const n = notes().length;
    if (!n) return "Technical details";
    return n === 1 ? "1 memory note" : n + " memory notes";
  };
  return (
    <Show when={notes().length || diagnostic()}>
      <Disclosure class="text-xs text-koma-dim" onToggle={(e) => setOpen(e.currentTarget.open)} summaryClass="rounded-md py-1 focus-visible:outline-2 focus-visible:outline-koma-accent max-sm:min-h-11 max-sm:py-3" summary={summary()}>
        <Show when={props.memory}>
          {(memory) => <For each={notes()} keyed={e => e.seq}>
            {(event) => <MemoryRow memory={memory()} record={event()} />}
          </For>}
        </Show>
        <Show when={open() && diagnostic()}>{(text) => <span>{text()}</span>}</Show>
      </Disclosure>
    </Show>
  );
}

export function HistoryRow(
  props: import("./Events").ReviewProps & {
    scope?: Scope;
    canApprove?: boolean;
    visible?: boolean;
    liveContext?: import("@/core/bindings").TurnContext | null;
    activity?: string | null;
    resume?: (turn: string) => void;
    resumeDisabled?: boolean;
    activityAt?: number | null;
    compose?: () => void;
    switchAgent?: () => void;
    memory?: Memory;
    /** Given only to the newest reply, while a message can be sent. */
    next?: NextStepActions;
    newest?: boolean;
    reply?: () => void;
    reveal?: Reveal;
    row: HistoryEntry;
    session?: WorkerSession;
    agents?: Agent[];
  },
) {
  const row = () => props.row;
  const stats = createMemo(() => replyStats(row()));
  const work = createMemo(() => replySteps(row()));
  const quote = createMemo(() => replyOf(row().user ?? ""));
  const words = () => quote()?.rest ?? row().user;
  const stepped = () => work().parts.length > 0;
  // An automatic turn may end without a word. It then stays one line and its steps.
  const woken = () => row().user !== undefined && wakeLabel(row().record);
  const quiet = () => row().record.source === "automatic" && row().state === "completed" && !row().answer;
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
    (row().state === "cancelled" && !!row().reason);
  const explanation = () => {
    const reason = row().reason;
    if (row().state === "uncertain" && reason === "login_required")
      return `Sign in to ${agent()} in a terminal, then choose Continue.`;
    if (reason === "model_unavailable" && row().record.engine === "kilo") return kiloUnavailable;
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
  const stopNotice = () => {
    const [now, cause] = stopped(row(), agent());
    if (row().state === "uncertain") return now;
    return `${row().state === "running" ? "Continuing" : "Continued"} after ${cause}.`;
  };
  const queued = () => row().state === "queued" && row().user !== undefined && !row().answer;
  const waiting = () => !queued() &&
    (!row().answer || !!props.activity || !!row().partial) &&
    (row().state === "queued" ||
      row().state === "accepted" ||
      row().state === "running");
  const notice = () => {
    const { record } = row();
    if (record.item.kind === "closed") return describe(record.item, "").join(" · ");
    if (record.item.kind === "worker" && !row().worker)
      return record.item.summary;
    if (record.item.kind === "tool" && directTitle(record.item) && !failureLabel(record.item))
      return record.item.summary;
  };
  return (
    <article data-last-seq={row().lastSeq} class={`group/row flex min-w-0 flex-col gap-1 text-xs leading-relaxed [overflow-wrap:anywhere] empty:hidden ${row().worker ? "py-1" : "py-3"}`}>
      <Show when={row().record.item.kind === "newConversation"}>
        <div class="flex items-center gap-3 text-koma-dim before:flex-1 before:border-t before:border-koma-border after:flex-1 after:border-t after:border-koma-border">
          New conversation
          <time>{clock.format(row().record.timestampMs)}</time>
        </div>
      </Show>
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
      <Show when={woken()}>
        {(label) => <p class="@container flex flex-wrap items-center gap-x-1.5 text-koma-dim">
          <span>{label()} · {wakeText(row().user ?? "")}</span>
          <Show when={queued()}><span role="status" aria-live="off">Queued</span></Show>
          <Show when={quiet() && stats()}>{(value) => <ReplyStats value={value()} timed={stepped()} />}</Show>
        </p>}
      </Show>
      <Show when={row().about}>
        {(task) => {
          const title = () => props.session?.catalog?.()?.tasks?.find((item) => item.id === task())?.title;
          return (
            <Button size="xs" variant="ghost" class="max-w-[90%] self-end text-koma-dim" title={title()}
              disabled={!props.session?.props.openChatTask} onClick={() => props.session?.props.openChatTask?.(task())}>
              <span class="truncate">Comment on task #{task()}{title() ? ` · ${title()}` : ""}</span>
            </Button>
          );
        }}
      </Show>
      <Show when={row().user !== undefined && !woken()}>
          <div class="mb-3 max-w-[90%] self-end rounded-xl rounded-br-sm bg-koma-accent/15 text-[13px] px-3 py-2 whitespace-pre-wrap">
            <Show when={quote()}>{(quote) => <RepliedTo excerpt={quote().excerpt} request={row().record.request} reveal={props.reveal} />}</Show>
            <Show when={row().images && !!row().record.turn && props.scope} fallback={words()}>
              {(scope) => <SentImages text={words()} scope={scope()} turn={row().record.turn ?? ""} ids={row().images ?? []} />}
            </Show>
            <Show when={queued()}><span role="status" aria-live="off" class="ml-2 text-xs text-koma-dim">Queued</span></Show>
          </div>
      </Show>
      <Show when={row().worker && !covered()}>
        <TaskCard
          visible={props.visible}
          review={props.review}
          compose={props.compose}
          agents={props.agents}
          row={row()}
          session={props.session}
        />
      </Show>
      <Show when={notice()}>
        {(text) => <p class="text-koma-dim">{text()}</p>}
      </Show>
      <Compactions context={props.liveContext ?? row().context} />
      <Show when={!quiet() && (row().answer || stats() || row().shape)}>
        <div class="@container flex items-center gap-1.5 whitespace-nowrap text-koma-dim">
          <span aria-hidden="true" class="grid size-5 place-items-center rounded-md bg-koma-accent text-koma-bg font-bold">C</span>
          <strong class="hidden text-koma-fg @min-[380px]:inline">Coordinator</strong>
          <span class="truncate">{agent()}</span>
          <time>· {clock.format(row().answeredAt ?? row().record.timestampMs)}</time>
          <Show when={stepped() && !stats()?.tokens ? undefined : stats()}>{(value) => <ReplyStats value={value()} timed={stepped()} />}</Show>
        </div>
      </Show>
      <Show when={stepped()}>
        <StepsRow count={work().count} parts={work().parts} duration={stats()?.duration} />
      </Show>
      <Show when={row().unanswered}>
        <p class="text-koma-dim">No final answer was returned.</p>
      </Show>
      <Show when={row().answer}>
        {(answer) => (
          <>
            <div class="text-[13px] leading-5 text-koma-fg"><ChatProse text={answer().join("")} /></div>
            <Show when={row().truncated}>
              <p class="text-koma-dim">Reply shortened</p>
            </Show>
            <AnswerActions row={row()} newest={props.newest} reply={props.reply} />
          </>
        )}
      </Show>
      <Show when={props.next}>{(actions) => <NextStep row={row()} actions={actions()} />}</Show>
      <Show when={waiting()}>
        <Progress
          agent={agent()}
          row={row()}
          activity={props.activity}
          activityAt={props.activityAt}
          switchAgent={props.switchAgent}
        />
      </Show>
      <Show when={row().state === "uncertain" || row().continued}>
        <div class="flex flex-wrap items-center gap-2 text-xs text-koma-dim">
          <span>{stopNotice()}</span>
          {row().state === "running" ? "Your message was not sent again."
            : row().state === "uncertain" && !row().previousFailure && <>
              {/^(image_unavailable|effect_uncertain|login_required|quota_exhausted|engine_unavailable|network_unavailable)$/.test(row().reason ?? "") && explanation()}
              {props.resume && row().record.turn &&
                <Button size="sm" variant="outline" class="pointer-coarse:min-h-11" disabled={props.resumeDisabled} onClick={() => props.resume?.(row().record.turn!)}>Continue</Button>}
            </>}
        </div>
      </Show>
      <Show when={failure() && row().previousFailure}>
        <p class="rounded-lg bg-destructive/10 p-2"><strong>Earlier reply failed</strong> · {explanation()}</p>
      </Show>
      <Show when={failure() && !row().previousFailure}>
        <div class="rounded-lg border border-destructive/40 bg-destructive/10 p-2">
          <p role="alert" aria-live="off">{explanation()}</p>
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
            : props.canApprove ? "Waiting for your approval" : "Waiting for approval from the Space owner"}
        </p>
      </Show>
      <TrackedRequest row={row()} session={props.session} />
      <Show when={row().mindMap}>
        {(item) => <Loading><MindMapCard item={item()} session={props.session} /></Loading>}
      </Show>
      <For each={groupedFailures(row())}>
        {(group) => <p class={failure() ? "rounded-lg bg-destructive/10 p-2" : "text-koma-dim"}>
          {group.label}{group.count > 1 ? ` ×${group.count}` : ""}
        </p>}
      </For>
      <Details row={row()} memory={props.memory} />
    </article>
  );
}
