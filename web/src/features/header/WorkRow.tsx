import type {
  AgentAcknowledgement,
  WorkNotice,
  WorkQuestion,
} from "@/core/commands";
import { displayAgent } from "@/features/agents";
import { relativeNotificationTime } from "@/features/agents/lib/notify";
import { questionRevision, workNotices } from "@/features/agents/workNotices";
import { Button } from "@/ui/button";
import { Icon } from "@/ui/icon";
import {
  Cancel01Icon,
  CheckmarkCircle02Icon,
} from "@hugeicons/core-free-icons";
import { createSignal, Loading, lazy, Show } from "solid-js";

const OwnerQuestion = lazy(
  () => import("@/features/orchestration/coordinator-chat/OwnerQuestion"),
  { export: "OwnerQuestion" },
);

function decisionContext(question: WorkQuestion) {
  const { approval, createdAt, ...decision } = question;
  return {
    createdAt: createdAt ?? undefined,
    decision: { ...decision, planApproval: !!approval },
    plan: approval ? { ...approval, approved: false } : undefined,
    doneMeans: approval?.doneMeans ?? undefined,
  };
}

/** One task or Coordinator chat: what it is, where, and what it wants. */
export function WorkRow(props: {
  row: WorkNotice;
  pending: boolean;
  onAcknowledge: (action: AgentAcknowledgement) => void;
  onOpen: () => void;
}) {
  const [answering, setAnswering] = createSignal(false);
  const row = () => props.row;
  const needs = () => row().group === "needs";
  const inline = () => {
    const q = row().question;
    return q?.remaining ? undefined : q;
  };
  const tone = () => {
    if (row().kind === "error") return "text-destructive";
    return needs() ? "text-primary" : "text-muted-foreground";
  };
  const who = () => {
    const { task, provider } = row();
    const agent = provider && displayAgent(provider);
    if (task != null) return agent;
    return agent ? `Coordinator · ${agent}` : "Coordinator";
  };
  return (
    <div data-work={row().id}>
      <div class="flex items-start rounded-md hover:bg-accent">
        <button
          type="button"
          class="flex min-w-0 flex-1 items-start gap-2.5 rounded-md px-2 py-2 text-left"
          onClick={() => {
            const target = row();
            props.onOpen();
            workNotices.open?.(target);
          }}
        >
          <span
            class={`flex h-4 w-4 shrink-0 items-center justify-center ${tone()}`}
          >
            <Show
              when={row().kind === "finished"}
              fallback={<span class="size-1.5 rounded-full bg-current" />}
            >
              <Icon icon={CheckmarkCircle02Icon} size={15} strokeWidth={1.75} />
            </Show>
          </span>
          <span class="min-w-0 flex-1">
            <span class="flex min-w-0 items-baseline gap-2 text-xs text-foreground">
              <span class="line-clamp-2 min-w-0 flex-1 wrap-anywhere">{row().title}</span>
              <span class="shrink-0 text-[10px] tabular-nums text-muted-foreground">
                {relativeNotificationTime(row().at)}
              </span>
            </span>
            <span class="flex min-w-0 gap-1 text-[10px] text-muted-foreground">
              <span
                class={`shrink-0 ${tone()} ${needs() ? "font-medium" : ""}`}
              >
                {row().label}
              </span>
              <span class="min-w-0 truncate">
                · {row().spaceName}
                <Show when={who()}> · {who()}</Show>
              </span>
            </span>
          </span>
        </button>
        <button
          type="button"
          class="flex size-7 shrink-0 items-center justify-center rounded-md pointer-coarse:size-11 text-muted-foreground hover:bg-popover hover:text-foreground disabled:opacity-50"
          aria-label="Dismiss notification"
          title="Dismiss notification"
          disabled={props.pending}
          onClick={() => {
            const notice = row();
            const {
              id,
              spaceId,
              activationEpoch,
              chatId,
              task,
              revision,
              kind,
              leafId,
              at,
            } = notice;
            props.onAcknowledge({
              kind: "dismiss-work",
              id,
              version: {
                spaceId,
                activationEpoch,
                chatId: chatId ?? null,
                task,
                revision,
                kind,
                leafId,
                at,
                questionRevision: questionRevision(notice) ?? null,
              },
            });
          }}
        >
          <Icon icon={Cancel01Icon} size={14} />
        </button>
      </div>
      {/* On its own line, so the title says which decision it is. */}
      <Show when={inline()}>
        <div class="pb-2 pl-8.5">
          <Button
            size="sm"
            aria-expanded={answering() ? "true" : "false"}
            onClick={() => setAnswering((open) => !open)}
          >
            {answering() ? "Close" : "Review decision"}
          </Button>
        </div>
      </Show>
      <Show when={answering() && inline()}>
        {(question) => (
          <div class="px-2 pb-2 pl-8.5">
            <Loading>
              <OwnerQuestion
                inline
                scope={row()}
                task={{
                  id: row().task ?? 0,
                  title: row().title,
                  note: row().note,
                  revision: row().revision,
                  status: "needs_you",
                  ...decisionContext(question()),
                }}
              />
            </Loading>
          </div>
        )}
      </Show>
    </div>
  );
}
