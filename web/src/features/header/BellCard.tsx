import type {
  AgentAcknowledgement,
  AgentEntity,
  AgentNotification,
  AgentState,
  PendingPermission,
  WorkNotice,
} from "@/core/commands";
import { AgentPermission, displayAgent } from "@/features/agents";
import {
  awayDuration,
  relativeNotificationTime,
} from "@/features/agents/lib/notify";
import { sessionStatus } from "@/features/agents/monitor/activity";
import { workNotices } from "@/features/agents/workNotices";
import { AgentMark } from "@/features/header/AgentMark";
import { WorkRow } from "@/features/header/WorkRow";
import { Icon } from "@/ui/icon";
import {
  Cancel01Icon,
  CheckmarkCircle02Icon,
  Notification01Icon,
  NotificationOff01Icon,
} from "@hugeicons/core-free-icons";
import { createMemo, For, Show } from "solid-js";

const rowClass =
  "flex w-full items-center gap-2.5 rounded-md px-2 py-2 text-left transition-colors hover:bg-accent";
const notificationLabels = {
  attention: "needs input",
  finished: "finished",
  error: "failed",
  ended: "ended",
};

const statusLabels: Record<AgentState, string> = {
  starting: "running",
  working: "working",
  "needs-input": "waiting",
  "needs-approval": "waiting",
  done: "finished",
  error: "failed",
  idle: "idle",
  exited: "exited",
};

// Shown with the card, so it loads in the same chunk.
export { AgentAlerts } from "@/features/header/AgentAlerts";

export type BellDecision = {
  tabId: number;
  leafId: number;
  agent?: string;
  permission: PendingPermission;
};

function wantsAttention({ session }: AgentEntity) {
  return (
    session?.state === "needs-input" ||
    session?.state === "needs-approval" ||
    session?.state === "error" ||
    (session?.pendingPermissions.length ?? 0) > 0
  );
}

export function BellCard(props: {
  history: readonly AgentNotification[];
  work?: readonly WorkNotice[];
  onOpen?: () => void;
  entities: readonly AgentEntity[];
  decisions: readonly BellDecision[];
  activeCount: number;
  awaySince: number | null;
  returnedAt: number;
  undoToken?: string;
  pending: boolean;
  error?: string;
  onAcknowledge: (action: AgentAcknowledgement) => void;
  onActivate: (tabId: number, leafId: number) => void;
}) {
  const needs = createMemo(() =>
    props.history.filter((line) => line.group === "needs"),
  );
  const news = createMemo(() =>
    props.history.filter((line) => line.group === "new"),
  );
  const work = (group: WorkNotice["group"]) =>
    props.work?.filter((row) => row.group === group) ?? [];
  // The row of its task says it for a worker; a permission needs its buttons.
  const folded = ({ leafId, session }: AgentEntity) =>
    !session?.pendingPermissions.length &&
    leafId != null &&
    work("needs").some((row) => row.leafId === leafId);
  const waiting = createMemo(() =>
    props.entities.filter((entity) => wantsAttention(entity) && !folded(entity)),
  );
  const other = createMemo(() =>
    props.entities.filter((entity) => !wantsAttention(entity)),
  );
  const away = () => {
    const since = props.awaySince;
    if (
      since == null ||
      !props.history.some(
        (line) => line.at >= since && line.at <= props.returnedAt,
      )
    )
      return;
    return awayDuration(props.returnedAt - since);
  };
  const renderWork = (row: () => WorkNotice) => (
    <WorkRow
      row={row()}
      pending={props.pending}
      onAcknowledge={props.onAcknowledge}
      onOpen={() => props.onOpen?.()}
    />
  );
  const spaceOf = ({ tabId }: AgentNotification) => {
    const name = tabId == null ? undefined : workNotices.spaceOf?.(tabId);
    return name ? `${name} · ` : "";
  };
  const mute = (line: AgentNotification) => {
    if (line.tabId == null) return;
    props.onAcknowledge({
      kind: "mute",
      tabId: line.tabId,
      leafId: line.leafId,
      muted: !line.muted,
    });
  };
  const renderLine = (item: () => AgentNotification) => (
    <div class="group flex items-center rounded-md hover:bg-accent">
      <button
        type="button"
        class="flex min-w-0 flex-1 items-center gap-2.5 rounded-md px-2 py-2 text-left"
        disabled={item().tabId == null}
        onClick={() => {
          const { tabId, leafId } = item();
          if (tabId != null) props.onActivate(tabId, leafId);
        }}
      >
        <span class="flex w-4 shrink-0 items-center justify-center">
          <Show
            when={item().kind === "finished"}
            fallback={
              <span
                class={`size-1.5 rounded-full ${item().kind === "error" ? "bg-destructive" : item().group === "needs" && !item().muted ? "bg-primary" : "bg-muted-foreground/60"}`}
              />
            }
          >
            <Icon
              icon={CheckmarkCircle02Icon}
              size={15}
              strokeWidth={1.75}
              class="text-muted-foreground"
            />
          </Show>
        </span>
        <span class="min-w-0 flex-1">
          <span class="block truncate text-xs text-foreground">
            {displayAgent(item().agent)}{" "}
            <span class="text-muted-foreground">
              {notificationLabels[item().kind]}
            </span>
          </span>
          <span class="block truncate text-[10px] tabular-nums text-muted-foreground">
            {spaceOf(item())}
            {relativeNotificationTime(item().at)}
            {item().muted ? " · Muted" : ""}
          </span>
        </span>
      </button>
      <Show when={item().tabId != null}>
        <button
          type="button"
          class={actionClass}
          aria-label={item().muted ? "Unmute pane" : "Mute pane"}
          title={item().muted ? "Unmute pane" : "Mute pane"}
          disabled={props.pending}
          onClick={() => mute(item())}
        >
          <Icon
            icon={item().muted ? Notification01Icon : NotificationOff01Icon}
            size={14}
          />
        </button>
      </Show>
      <button
        type="button"
        class={actionClass}
        aria-label="Dismiss notification"
        title="Dismiss notification"
        disabled={props.pending}
        onClick={() => props.onAcknowledge({ kind: "dismiss", id: item().id })}
      >
        <Icon icon={Cancel01Icon} size={14} />
      </button>
    </div>
  );

  const renderEntity = (entity: () => AgentEntity) => (
    <Show when={entity().session}>
      {(session) => (
        <>
          <StatusRow
            agent={session().agent}
            state={session().state}
            quiet={sessionStatus(session()) === "quiet"}
            disabled={entity().tabId == null || entity().leafId == null}
            onClick={() => {
              const { tabId, leafId } = entity();
              if (tabId == null || leafId == null) return;
              props.onActivate(tabId, leafId);
            }}
          />
          <For
            each={session().pendingPermissions}
            keyed={(permission) =>
              permission.requestId ??
              JSON.stringify([
                permission.at,
                permission.tool,
                permission.inputPreview,
              ])
            }
          >
            {(permission) => <AgentPermission permission={permission()} />}
          </For>
        </>
      )}
    </Show>
  );
  return (
    <>
      <div class="flex h-10 shrink-0 items-center gap-2 px-3">
        <span class="text-[13px] font-medium text-foreground">
          Notifications
        </span>
        <Show when={props.activeCount > 0}>
          <span class="rounded-full bg-accent px-1.5 py-0.5 text-[10px] tabular-nums text-muted-foreground">
            {props.activeCount} active
          </span>
        </Show>
        <div class="ml-auto flex items-center gap-1">
          <Show when={props.history.length || work("new").length}>
            <button
              type="button"
              class={textActionClass}
              title="Clear history"
              disabled={props.pending}
              onClick={() => props.onAcknowledge({ kind: "clear-history" })}
            >
              Clear
            </button>
          </Show>
          <Show
            when={props.undoToken}
            fallback={
              <Show when={news().some((line) => !line.muted) || work("new").length}>
                <button
                  type="button"
                  class={textActionClass}
                  disabled={props.pending}
                  onClick={() => props.onAcknowledge({ kind: "skip" })}
                >
                  Skip all
                </button>
              </Show>
            }
          >
            {(token) => (
              <button
                type="button"
                class={textActionClass}
                disabled={props.pending}
                onClick={() =>
                  props.onAcknowledge({ kind: "undo", token: token() })
                }
              >
                Undo
              </button>
            )}
          </Show>
        </div>
      </div>
      <Show when={props.error}>
        <p
          role="alert"
          class="border-t border-border/60 px-3 py-2 text-xs text-destructive"
        >
          {props.error}
        </p>
      </Show>
      <Show when={away()}>
        {(duration) => (
          <p class="border-t border-border/60 px-3 py-2 text-xs text-muted-foreground">
            While you were away{" "}
            <span class="font-medium tabular-nums text-foreground">
              {duration()}
            </span>
          </p>
        )}
      </Show>
      <div class="max-h-[min(24rem,65dvh)] overflow-y-auto overscroll-contain border-t border-border/60 p-1">
        <Show
          when={
            waiting().length ||
            needs().length ||
            props.decisions.length ||
            work("needs").length
          }
        >
          <section aria-label="Needs you" class="pb-1">
            <h2 class={sectionTitle}>Needs you</h2>
            <For
              each={props.decisions}
              keyed={(decision) =>
                decision.permission.requestId ??
                JSON.stringify([
                  decision.tabId,
                  decision.leafId,
                  decision.permission.at,
                  decision.permission.tool,
                  decision.permission.inputPreview,
                ])
              }
            >
              {(decision) => (
                <div>
                  <button
                    type="button"
                    class={rowClass}
                    onClick={() =>
                      props.onActivate(decision().tabId, decision().leafId)
                    }
                  >
                    <span class="min-w-0 flex-1 truncate text-xs text-foreground">
                      Tab {decision().tabId}
                    </span>
                  </button>
                  <AgentPermission permission={decision().permission} />
                </div>
              )}
            </For>
            <For each={work("needs")} keyed={(row) => row.id}>
              {renderWork}
            </For>
            <For each={waiting()} keyed={(entity) => entity.session?.ptyId}>
              {renderEntity}
            </For>
            <For each={needs()} keyed={(line) => line.id}>
              {renderLine}
            </For>
          </section>
        </Show>
        <Show when={news().length || work("new").length}>
          <section aria-label="New" class="pb-1">
            <h2 class={sectionTitle}>New</h2>
            <For each={work("new")} keyed={(row) => row.id}>
              {renderWork}
            </For>
            <For each={news()} keyed={(line) => line.id}>
              {renderLine}
            </For>
          </section>
        </Show>
        <Show when={other().length}>
          <section aria-label="Active agents">
            <h2 class={sectionTitle}>Active agents</h2>
            <For each={other()} keyed={(entity) => entity.session?.ptyId}>
              {renderEntity}
            </For>
          </section>
        </Show>
        <Show
          when={
            !props.entities.length &&
            !props.history.length &&
            !props.decisions.length &&
            !props.work?.length
          }
        >
          <p class="px-3 py-5 text-center text-xs text-muted-foreground">
            No agent activity yet.
          </p>
        </Show>
      </div>
    </>
  );
}

const sectionTitle = "px-2 pt-2 pb-1 text-xs font-medium text-muted-foreground";
const textActionClass =
  "rounded-md px-2 py-1 text-xs text-muted-foreground hover:bg-accent hover:text-foreground disabled:opacity-50";
const actionClass =
  "flex size-7 shrink-0 items-center justify-center rounded-md pointer-coarse:size-9 text-muted-foreground hover:bg-popover hover:text-foreground disabled:opacity-50";

function StatusRow(props: {
  agent: string;
  state: AgentState;
  quiet?: boolean;
  disabled?: boolean;
  onClick: () => void;
}) {
  const waiting = () =>
    props.state === "needs-input" || props.state === "needs-approval";
  const text = () => (props.quiet ? "quiet" : statusLabels[props.state]);
  return (
    <button
      type="button"
      class={rowClass}
      disabled={props.disabled}
      aria-label={`${displayAgent(props.agent)} ${text()}`}
      onClick={() => props.onClick()}
    >
      <AgentMark agent={props.agent} size={16} />
      <span class="flex-1 truncate text-xs text-foreground">
        {displayAgent(props.agent)}
      </span>
      <span
        class={`flex items-center gap-1.5 text-xs ${waiting() ? "font-medium text-primary" : "text-muted-foreground"}`}
      >
        <Show when={waiting()}>
          <span class="size-1.5 rounded-full bg-primary" />
        </Show>
        {text()}
      </span>
    </button>
  );
}
