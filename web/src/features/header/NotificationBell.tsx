import {
  type AgentAcknowledgement,
  type AgentEntity,
  type AgentsSummary,
  commands,
} from "@/core/commands";
import type { BellDecision } from "@/features/header/BellCard";
import { Button } from "@/ui/button";
import { CountBadge } from "@/ui/count-badge";
import { Icon } from "@/ui/icon";
import { Popover } from "@/ui/popover";
import { Notification01Icon } from "@hugeicons/core-free-icons";
import {
  createEffect,
  createMemo,
  createSignal,
  lazy,
  onCleanup,
  Show,
} from "solid-js";

const AgentAlerts = lazy(() => import("@/features/header/BellCard"), {
  export: "AgentAlerts",
});
const BellCard = lazy(() => import("@/features/header/BellCard"), {
  export: "BellCard",
});
const label = "Agent notifications";

export function NotificationBell(props: {
  summary?: AgentsSummary;
  entities?: readonly AgentEntity[];
  webDecisions?: readonly BellDecision[];
  onActivate: (tabId: number, leafId: number) => void;
}) {
  const muted = (agent?: string) =>
    !!agent && !!props.summary?.mutedAgents.includes(agent);
  // Muting leaves out what is done or needs input, never a permission request.
  const active = createMemo(
    () =>
      props.entities?.filter(
        ({ session }) =>
          session &&
          session.state !== "exited" &&
          (!muted(session.agent) ||
            session.state === "needs-approval" ||
            session.pendingPermissions.length > 0),
      ) ?? [],
  );
  const failed = () =>
    [
      ...(props.summary?.work ?? []),
      ...(props.summary?.history.filter((line) => !line.read) ?? []),
    ].filter((line) => line.group === "needs" && line.kind === "error").length;
  const needs = () =>
    Math.max(0, (props.summary?.needs ?? 0) - failed()) +
    (props.webDecisions?.length ?? 0);
  const finished = () =>
    (props.summary?.badge ?? 0) - (props.summary?.needs ?? 0);
  const title = () =>
    [
      label,
      needs() && `${needs()} need you`,
      failed() && `${failed()} failed`,
      finished() && `${finished()} finished`,
    ]
      .filter(Boolean)
      .join(" · ");
  const [returnedAt, setReturnedAt] = createSignal(0);
  const [undoToken, setUndoToken] = createSignal<string>();
  const [pending, setPending] = createSignal(false);
  const [error, setError] = createSignal<string>();
  let undoTimer: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(undoTimer));
  createEffect(
    () => props.summary?.awaySince,
    (since) => {
      if (since != null) setReturnedAt(Date.now());
    },
  );

  async function acknowledge(action: AgentAcknowledgement) {
    if (pending() && action.kind !== "read-history") return;
    const actionPending = action.kind !== "read-history";
    if (actionPending) setPending(true);
    setError(undefined);
    try {
      const token = await commands.agentAcknowledge(action);
      if (action.kind === "skip" && typeof token === "string") {
        clearTimeout(undoTimer);
        setUndoToken(token);
        undoTimer = setTimeout(() => setUndoToken(undefined), 10_000);
      }
      if (action.kind === "undo") setUndoToken(undefined);
    } catch {
      setError(
        action.kind === "undo"
          ? "Skip is no longer available to undo."
          : "Could not update notifications.",
      );
    } finally {
      if (actionPending) setPending(false);
    }
  }

  return (
    <Popover
      label={label}
      align="end"
      offset={8}
      class="w-[min(22rem,calc(100vw-16px))] gap-0 overflow-hidden p-0"
      onOpen={() => {
        if (props.summary) void acknowledge({ kind: "read-history" });
      }}
      trigger={(trigger) => (
        <Button
          type="button"
          variant="ghost"
          size="icon"
          class="relative size-7 shrink-0 rounded-md text-muted-foreground hover:bg-accent hover:text-foreground"
          title={title()}
          aria-label={label}
          aria-haspopup="dialog"
          aria-expanded={trigger.open() ? "true" : "false"}
          aria-controls={trigger.open() ? trigger.id : undefined}
          onClick={trigger.toggle}
        >
          <Icon icon={Notification01Icon} size={16} strokeWidth={1.75} />
          <Show when={needs() > 0}>
            <CountBadge
              of={needs()}
              class="-top-0.5 bg-primary text-primary-foreground"
            />
          </Show>
          <Show when={failed() > 0 || finished() > 0}>
            <span
              aria-hidden="true"
              class={`absolute right-1 size-1.5 rounded-full ${failed() > 0 ? "bg-destructive" : "bg-primary"} ${needs() > 0 ? "bottom-1" : "top-1"}`}
            />
          </Show>
        </Button>
      )}
    >
      {(close) => (
        <>
          <BellCard
            history={props.summary?.history ?? []}
            work={props.summary?.work}
            onOpen={close}
            entities={active()}
            decisions={props.webDecisions ?? []}
            activeCount={props.summary?.activeCount ?? 0}
            awaySince={props.summary?.awaySince ?? null}
            returnedAt={returnedAt()}
            undoToken={undoToken()}
            pending={pending()}
            error={error()}
            onAcknowledge={(action) => void acknowledge(action)}
            onActivate={(tabId, leafId) => {
              close();
              props.onActivate(tabId, leafId);
            }}
          />
          <AgentAlerts
            muted={props.summary?.mutedAgents}
            workOff={props.summary?.workOff}
            onMuteWork={(muted) =>
              void acknowledge({ kind: "mute-work", muted })
            }
            pending={pending()}
            onMute={(agent, muted) =>
              void acknowledge({ kind: "mute-agent", agent, muted })
            }
          />
        </>
      )}
    </Popover>
  );
}
