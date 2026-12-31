import type { ChatAgent_Serialize as Agent } from "@/core/bindings";
import { Button } from "@/ui/button";
import { Disclosure } from "@/ui/disclosure";
import { createMemo, createSignal, For, Loading, lazy, Show } from "solid-js";
import { reviewing } from "../ApprovalBar";
import { hasEvidence } from "../TaskEvidence";
import { taskRunId } from "../TaskRowModel";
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
import { Progress, recovery, stopped } from "./ReplyProgress";
import { ReplyStats, replyStats } from "./ReplyStats";
import { replyOf } from "./replyQuote";
import { StepsRow } from "./StepsRow";
import { failureLabel, groupedFailures, replySteps } from "./steps";
import { TrackedRequest } from "./TaskTracking";
import { wakeLabel, wakeText } from "./Wake";

const MindMapCard = lazy(() => import("./MindMapCard"));

const clock = new Intl.DateTimeFormat(undefined, {
  hour: "2-digit",
  minute: "2-digit",
});

function Details(props: { row: HistoryEntry; memory?: Memory }) {
  const [open, setOpen] = createSignal(false);
  const notes = () =>
    props.row.events.filter((e) => e.item.kind === "memoryUpdated");
  const diagnostic = () =>
    ["failed", "uncertain"].includes(props.row.state ?? "")
      ? [props.row.state, props.row.reason].filter(Boolean).join(" · ")
      : "";
  const summary = () => {
    const n = notes().length;
    if (!n) return "Technical details";
    return n === 1 ? "1 memory note" : `${n} memory notes`;
  };
  return (
    <Show when={notes().length || diagnostic()}>
      <Disclosure
        class="text-xs text-koma-dim"
        onToggle={(e) => setOpen(e.currentTarget.open)}
        summaryClass="rounded-md py-1 focus-visible:outline-2 focus-visible:outline-koma-accent max-sm:min-h-11 max-sm:py-3"
        summary={summary()}
      >
        <Show when={props.memory}>
          {(memory) => (
            <For each={notes()} keyed={(e) => e.seq}>
              {(event) => <MemoryRow memory={memory()} record={event()} />}
            </For>
          )}
        </Show>
        <Show when={open() && diagnostic()}>
          {(text) => <span>{text()}</span>}
        </Show>
      </Disclosure>
    </Show>
  );
}

export function HistoryRow(
  props: import("./Events").ReviewProps & {
    scope?: Scope;
    /** Whether the decision block of the log stands for this task. */
    decided?: (task: string | null) => boolean;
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
  const words = () => quote()?.rest ?? row().groupAnswer?.() ?? row().user;
  const stepped = () => work().parts.length > 0;
  // An automatic turn may end without a word. It then stays one line and its steps.
  const woken = () => row().user !== undefined && wakeLabel(row().record);
  const quiet = () =>
    row().record.source === "automatic" &&
    row().state === "completed" &&
    !row().answer;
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
    row().state === "failed" || (row().state === "cancelled" && !!row().reason);
  const explanation = () => {
    const reason = row().reason;
    if (row().state === "uncertain" && reason === "login_required")
      return `Sign in to ${agent()} in a terminal, then choose Continue.`;
    if (reason === "model_unavailable" && row().record.engine === "kilo")
      return kiloUnavailable;
    const detail =
      (reason === "quota_exhausted"
        ? rateLimitMessage(row().record.engine)
        : undefined) ?? recovery(reason, agent());
    return !row().answer &&
      ((row().state === "cancelled" && reason === "stale_context") ||
        /^engine_(launch_failed|stage_failed|spawn_failed|bridge_.*|grant_failed|version_failed|tool_mismatch|unavailable)$/.test(
          reason ?? "",
        ))
      ? `Your message was not delivered. ${detail}`
      : detail;
  };
  /** The card adds nothing to the decision block of the same task. */
  const repeated = (worker: NonNullable<HistoryEntry["worker"]>) => {
    if (worker.run || props.review || !props.decided?.(worker.task))
      return false;
    const task = props.session
      ?.catalog?.()
      ?.tasks?.find((t) => String(t.id) === worker.task);
    return (
      !!task &&
      !taskRunId(task, props.session) &&
      !task.phases?.length &&
      !hasEvidence(task)
    );
  };
  const covered = () => {
    const worker = row().worker;
    if (!worker || (row().report && row().status !== "question")) return false;
    return (
      reviewing(props.session?.key, worker.task, worker.run) || repeated(worker)
    );
  };
  const stopNotice = () => {
    const [now, cause] = stopped(row(), agent());
    if (row().state === "uncertain") return now;
    return `${row().state === "running" ? "Continuing" : "Continued"} after ${cause}.`;
  };
  const queued = () =>
    row().state === "queued" && row().user !== undefined && !row().answer;
  const waiting = () =>
    !queued() &&
    (!row().answer || !!props.activity || !!row().partial) &&
    (row().state === "queued" ||
      row().state === "accepted" ||
      row().state === "running");
  const notice = () => {
    const { record } = row();
    if (record.item.kind === "closed")
      return describe(record.item, "").join(" · ");
    if (record.item.kind === "worker" && !row().worker)
      return record.item.summary;
    if (
      record.item.kind === "tool" &&
      directTitle(record.item) &&
      !failureLabel(record.item)
    )
      return record.item.summary;
  };
  return (
    <article
      data-last-seq={row().lastSeq}
      class={`group/row ${row().worker ? "py-1" : "py-3"}`}
    >
      <Show when={row().record.item.kind === "newConversation"}>
        <div class="conversation-divider">
          New conversation
          <time>{clock.format(row().record.timestampMs)}</time>
        </div>
      </Show>
      <Show when={marker()}>
        {(change) => (
          <div class="engine-change">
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
        {(label) => (
          <p class="@container flex flex-wrap items-center gap-x-1.5 text-koma-dim">
            <span>
              {label()} · {wakeText(row().user ?? "")}
            </span>
            <Show when={queued()}>
              <span role="status" aria-live="off">
                Queued
              </span>
            </Show>
            <Show when={quiet() && stats()}>
              {(value) => <ReplyStats value={value()} timed={stepped()} />}
            </Show>
          </p>
        )}
      </Show>
      <Show when={row().about}>
        {(task) => {
          const title = () =>
            props.session
              ?.catalog?.()
              ?.tasks?.find((item) => item.id === task())?.title;
          return (
            <Button
              size="xs"
              variant="ghost"
              class="max-w-[90%] self-end text-koma-dim"
              title={title()}
              disabled={!props.session?.props.openChatTask}
              onClick={() => props.session?.props.openChatTask?.(task())}
            >
              <span class="truncate">
                Comment on task #{task()}
                {title() ? ` · ${title()}` : ""}
              </span>
            </Button>
          );
        }}
      </Show>
      <Show when={row().user !== undefined && !woken()}>
        <div data-message="user">
          <Show when={quote()}>
            {(quote) => (
              <RepliedTo
                excerpt={quote().excerpt}
                request={row().record.request}
                reveal={props.reveal}
              />
            )}
          </Show>
          <Show
            when={row().images && !!row().record.turn && props.scope}
            fallback={words()}
          >
            {(scope) => (
              <SentImages
                text={words()}
                scope={scope()}
                turn={row().record.turn ?? ""}
                ids={row().images ?? []}
              />
            )}
          </Show>
          <Show when={queued()}>
            <span
              role="status"
              aria-live="off"
              class="ml-2 text-xs text-koma-dim"
            >
              Queued
            </span>
          </Show>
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
          <span
            aria-hidden="true"
            class="grid size-5 place-items-center rounded-md bg-koma-accent text-koma-bg font-bold"
          >
            C
          </span>
          <strong class="hidden text-koma-fg @min-[380px]:inline">
            Coordinator
          </strong>
          <span class="truncate">{agent()}</span>
          <time>
            · {clock.format(row().answeredAt ?? row().record.timestampMs)}
          </time>
          <Show when={stepped() && !stats()?.tokens ? undefined : stats()}>
            {(value) => <ReplyStats value={value()} timed={stepped()} />}
          </Show>
        </div>
      </Show>
      <Show when={stepped()}>
        <StepsRow
          count={work().count}
          parts={work().parts}
          duration={stats()?.duration}
        />
      </Show>
      <Show when={row().unanswered}>
        <p class="text-koma-dim">No final answer was returned.</p>
      </Show>
      <Show when={row().answer}>
        {(answer) => (
          <>
            <div
              data-message="reply"
              class="text-[13px] leading-5 text-koma-fg"
            >
              <ChatProse text={answer().join("")} />
            </div>
            <Show when={row().truncated}>
              <p class="text-koma-dim">Reply shortened</p>
            </Show>
            <AnswerActions
              row={row()}
              newest={props.newest}
              reply={props.reply}
            />
          </>
        )}
      </Show>
      <Show when={props.next}>
        {(actions) => <NextStep row={row()} actions={actions()} />}
      </Show>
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
          {row().state === "running"
            ? "Your message was not sent again."
            : row().state === "uncertain" &&
              !row().previousFailure && (
                <>
                  {/^(image_unavailable|effect_uncertain|handover_uncertain|login_required|quota_exhausted|engine_unavailable|network_unavailable)$/.test(
                    row().reason ?? "",
                  ) && explanation()}
                  {props.resume && row().record.turn && (
                    <Button
                      size="sm"
                      variant="outline"
                      class="pointer-coarse:min-h-11"
                      disabled={props.resumeDisabled}
                      onClick={() => {
                        const turn = row().record.turn;
                        if (turn) props.resume?.(turn);
                      }}
                    >
                      Continue
                    </Button>
                  )}
                </>
              )}
        </div>
      </Show>
      <Show when={failure() && row().previousFailure}>
        <p class="rounded-lg bg-destructive/10 p-2">
          <strong>Earlier reply failed</strong> · {explanation()}
        </p>
      </Show>
      <Show when={failure() && !row().previousFailure}>
        <div class="rounded-lg border border-destructive/40 bg-destructive/10 p-2">
          <p role="alert" aria-live="off">
            {explanation()}
          </p>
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
            : props.canApprove
              ? "Waiting for your approval"
              : "Waiting for approval from the Space owner"}
        </p>
      </Show>
      <TrackedRequest row={row()} session={props.session} />
      <Show when={row().mindMap}>
        {(item) => (
          <Loading>
            <MindMapCard item={item()} session={props.session} />
          </Loading>
        )}
      </Show>
      <For each={groupedFailures(row())}>
        {(group) => (
          <p
            class={
              failure() ? "rounded-lg bg-destructive/10 p-2" : "text-koma-dim"
            }
          >
            {group.label}
            {group.count > 1 ? ` ×${group.count}` : ""}
          </p>
        )}
      </For>
      <Details row={row()} memory={props.memory} />
    </article>
  );
}
