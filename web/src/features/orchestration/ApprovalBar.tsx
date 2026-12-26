import Checkout from "./Checkout";
import { Button } from "@/ui/button";
import {
  createEffect,
  createSignal,
  For,
  onCleanup,
  onSettled,
  Show,
  untrack,
} from "solid-js";
import { agentName, agentNames, TrustHint } from "./AgentSelect";
import { ALLOW_AT_ONCE, ALLOW_TOTAL, errorText, MAX_WORKERS } from "./approveGroup";
import StopRequests from "./StopRequests";
import { TOOLS_NOTICE } from "./TaskRow";
import {
  createSession,
  sessionKey,
  setBars,
  type WorkerSessionProps,
} from "./WorkerPanel";

export type ApprovalBarProps = WorkerSessionProps & {
  /** Whether this bar holds a decision that must keep it mounted. */
  onHold?: (key: string, held: boolean) => void;
  /** The panel shows this one itself while the app shows no bar. */
  standIn?: boolean;
  /** The page shows another Space, so the bar names its own. */
  elsewhere?: boolean;
};

export default function ApprovalBar(props: ApprovalBarProps) {
  return (
    <Show keyed when={sessionKey(props)}>
      {(_key: string) => <Bar {...props} />}
    </Show>
  );
}

function Bar(props: ApprovalBarProps) {
  const session = createSession(props);
  onSettled(() => {
    if (untrack(() => props.standIn)) return;
    setBars((keys) => [...keys, session.key]);
    return () =>
      setBars((keys) => keys.filter((_, i) => i !== keys.indexOf(session.key)));
  });
  const [detailsOpen, setDetailsOpen] = createSignal(false);
  const [allow, setAllow] = createSignal(false);
  const catalog = () => session.catalog();
  const proposals = () => catalog()?.proposals ?? [];
  const proposed = () => {
    const list = proposals().slice(0, MAX_WORKERS);
    if (!list.length) return undefined;
    const ids = list.map((p) => p.id);
    return {
      ids,
      shown: session.shownFor(
        ids,
        list.map((p) => p.member),
      ),
    };
  };
  const activeGroup = () => session.group() ?? proposed();
  const shown = () => activeGroup()?.shown ?? [];
  const more = () => {
    const held = session.group();
    if (!held) return Math.max(0, proposals().length - MAX_WORKERS);
    return proposals().filter((p) => !held.ids.includes(p.id)).length;
  };
  const groupKey = () => {
    const held = session.group();
    if (held) return `g:${held.ids.join(",")}`;
    return `p:${proposals()
      .slice(0, MAX_WORKERS)
      .map((p) => p.id)
      .join(",")}`;
  };
  let lastGroupKey = untrack(groupKey);
  createEffect(
    () => groupKey(),
    (key) => {
      if (key === lastGroupKey) return;
      lastGroupKey = key;
      setAllow(false);
      setDetailsOpen(false);
    },
  );
  const coordName = () =>
    catalog()?.coordinatorState?.name ??
    catalog()?.coordinatorName ??
    "coordinator";
  const spaceLabel = () =>
    props.name ? `only in ${props.name}` : "only in this Space";
  const wants = () => shown().length;
  const summary = () =>
    `${coordName()} wants ${wants()} ${wants() === 1 ? "worker" : "workers"}`;
  const agentsLine = () =>
    `${shown()
      .slice(0, MAX_WORKERS)
      .map((member) => `${member.tabName} (${agentName(member.provider)})`)
      .join(", ")}${more() ? ` and ${more()} more` : ""}`;
  const stop = () => catalog()?.stops?.[0];
  const question = () =>
    session.runs().find((run) => run.status === "question");
  const showAllow = () =>
    catalog()?.canAllow === true &&
    catalog()?.approval !== "always" &&
    !session.group()?.claimed &&
    !session.group()?.approvalId;
  const hasDecision = () =>
    !!activeGroup() || !!stop() || !!question() || !!session.error();
  const barKey = () => props.key ?? session.key;
  createEffect(
    () => `${barKey()}\u0000${hasDecision() ? "1" : "0"}`,
    () => {
      props.onHold?.(barKey(), hasDecision());
    },
  );
  onCleanup(() => {
    props.onHold?.(barKey(), false);
    session.clearGroup();
  });

  function approve() {
    const group = activeGroup();
    if (!group || session.busy()) return;
    const allowNow =
      allow() && !session.group()?.claimed && !session.group()?.approvalId;
    setAllow(false);
    void session.approveProposals(group.ids, group.shown, allowNow);
  }

  function decline() {
    const group = activeGroup();
    if (!group || session.busy()) return;
    void session.declineProposals(group.ids);
  }

  return (
    <Show when={hasDecision()}>
      <section
        aria-label="Approval"
        aria-live="polite"
        class="flex min-w-0 max-w-full flex-col gap-2 overflow-x-hidden border-t border-koma-accent bg-koma-panel p-2 text-xs text-koma-fg"
      >
        <Show when={props.elsewhere}>
          <span class="truncate text-koma-dim">In Space {props.name}</span>
        </Show>
        <For each={shown()}>
          {(member) => (
            <Show when={!member.placementError} fallback={<span role="alert">{errorText(member.placementError)}</span>}>
              <Checkout value={member.checkout} />
            </Show>
          )}
        </For>
        <Show when={detailsOpen() || session.group()?.changed}>
          <section
            aria-label="Approval details"
            class="flex min-w-0 flex-col gap-2 border-b border-koma-border pb-2"
          >
            <Show when={session.group()?.changed}>
              <p class="break-words text-amber-600 dark:text-amber-400">
                Changed since you saw it. Review again before approving.
              </p>
            </Show>
            <For each={shown()}>
              {(member) => (
                <section
                  aria-label={`Details ${member.tabName}`}
                  class="flex min-w-0 flex-col gap-1"
                >
                  <div class="flex min-w-0 flex-wrap items-baseline gap-1">
                    <strong class="min-w-0 break-all">
                      {member.title?.trim() || member.tabName}
                    </strong>
                    <span class="min-w-0 break-words text-koma-dim">
                      · {member.tabName} · {agentName(member.provider)} ·{" "}
                      {member.model ?? "default model"}
                      <Show when={member.command}>
                        {" "}
                        · runs: <code class="break-all">{member.command}</code>
                      </Show>
                    </span>
                  </div>
                  <Show when={member.conversation}>
                    {(conversation) => (
                      <p class="break-words">
                        {conversation() === "continues"
                          ? `Continues the old conversation of ${member.previous}. If ${member.previous} is still running, approving ends it first.`
                          : "Starts a new conversation. The worker does not remember the earlier task."}
                        {member.sameTab
                          ? ` Uses the tab of ${member.previous}.`
                          : ""}
                      </p>
                    )}
                  </Show>
                  <Show when={member.tools === true}>
                    <p class="min-w-0 break-words text-koma-dim">
                      {TOOLS_NOTICE}
                    </p>
                  </Show>
                  <pre class="select-text whitespace-pre-wrap break-all">
                    {member.brief}
                  </pre>
                </section>
              )}
            </For>
            <Show when={showAllow()}>
              <label class="flex min-w-0 items-start gap-2">
                <input
                  type="checkbox"
                  class="mt-0.5 shrink-0"
                  checked={allow()}
                  onChange={(e) => setAllow(e.currentTarget.checked)}
                />
                <span class="min-w-0 break-words">
                  Allow for this session: {agentNames(shown().map((member) => member.provider))} with these
                  commands, {ALLOW_AT_ONCE} at once, {ALLOW_TOTAL} in total,{" "}
                  {spaceLabel()}. Ends with this coordinator.
                  <span class="block text-amber-600 dark:text-amber-400">
                    They then start without asking you, with any task text, at
                    your cost.
                  </span>
                </span>
              </label>
            </Show>
          </section>
        </Show>

        <Show when={activeGroup()}>
          <div class="flex min-w-0 flex-col gap-2 sm:flex-row sm:flex-wrap sm:items-center">
            <div class="flex w-full min-w-0 flex-col gap-0.5 sm:w-auto sm:flex-1">
              <strong class="break-words">{summary()}</strong>
              <span class="truncate text-koma-dim" title={agentsLine()}>
                {agentsLine()}
              </span>
              <TrustHint
                agents={shown().map((member) => member.provider)}
                asked={catalog()?.trustAsked}
              />
            </div>
            <div class="flex min-w-0 flex-wrap items-center gap-2">
              <Button
                size="sm"
                variant="outline"
                aria-expanded={
                  detailsOpen() || session.group()?.changed ? "true" : "false"
                }
                onClick={() => {
                  setDetailsOpen(!detailsOpen());
                  setAllow(false);
                }}
              >
                Details
              </Button>
              <Button
                size="sm"
                variant="outline"
                disabled={session.busy()}
                onClick={decline}
              >
                Decline
              </Button>
              <Button size="sm" disabled={session.busy()} onClick={approve}>
                Approve {wants()}
              </Button>
            </div>
          </div>
        </Show>

        <Show when={!activeGroup() && stop()}>
          {(request) => (
            <StopRequests
              requests={[request()]}
              disabled={session.busy()}
              decide={(id, allow) =>
                void session.act({ kind: "decideStop", id, allow })
              }
            />
          )}
        </Show>

        <Show when={!activeGroup() && !stop() && question()}>
          {(run) => (
            <div class="flex min-w-0 flex-wrap items-center gap-2">
              <div class="flex min-w-0 flex-1 flex-col gap-0.5">
                <strong class="break-words">{run().tabName} asks</strong>
                <span class="break-words text-koma-dim">
                  {run().report ?? "Needs your answer"}
                </span>
              </div>
              <Show when={run().tabId !== undefined}>
                <Button
                  size="sm"
                  variant="outline"
                  onClick={() => {
                    const tabId = run().tabId;
                    if (tabId !== undefined) session.focus(tabId);
                  }}
                >
                  Open tab
                </Button>
              </Show>
            </div>
          )}
        </Show>

        <Show when={session.error()}>
          <p role="alert" class="select-text break-words text-destructive">
            {errorText(session.error())}
          </p>
        </Show>
      </section>
    </Show>
  );
}
