import type {
  ChatAccess_Serialize as Access,
  ChatAgent_Serialize as Agent,
  ChatAction,
  ChatEngine,
  ChatRecord_Serialize,
  ChatReply_Serialize,
  ChatSnapshot_Serialize,
  ChatChoice_Serialize as Choice,
  Sharing,
} from "@/core/bindings";
import { Button } from "@/ui/button";
import { Checkbox } from "@/ui/checkbox";
import { Dialog } from "@/ui/dialog";
import { Disclosure } from "@/ui/disclosure";
import { Radio } from "@/ui/radio";
import { createEffect, createSignal, For, Show, untrack } from "solid-js";
import { AgentPicker, choiceLabel } from "./AgentPicker";
import { ContextRing, measuredWindow } from "./ContextUsage";
import { describe } from "./history";
import { Readiness } from "./Policy";

export function name(engine: ChatEngine, agents?: Agent[]) {
  return agents?.find((agent) => agent.id === engine)?.label ?? engine;
}
export const kiloUnavailable =
  "This model is unavailable right now. Choose another model.";

export function rateLimitMessage(engine: ChatEngine) {
  if (engine === "opencode" || engine === "kilo")
    return "The free public models are at their limit (429). Try later or choose another agent.";
  if (engine === "commandcode" || engine === "antigravity")
    return "The provider is at its request limit (429). Try later or choose another agent.";
}
const actions: Record<string, string> = {
  effort_reset:
    "The agent refused this thinking level. Reset to Default. Resend the message.",
  quota_exhausted:
    "Quota exhausted. Wait for the limit to reset or select another engine.",
  login_required: "Sign in using the CLI, then send a new message.",
  model_unavailable: "Model not available for this CLI. Choose CLI default.",
  engine_bridge_missing:
    "The bundled tyller-cli executable is missing or cannot run.",
  engine_bridge_spawn: "Tyller could not start the bundled tyller-cli bridge.",
  engine_bridge_failed: "The private tyller-cli bridge handshake failed.",
  engine_grant_failed:
    "Tyller could not authorize agent commands for this turn.",
  engine_stage_failed:
    "Tyller could not prepare the isolated engine directory.",
  engine_spawn_failed: "The Python 3 engine supervisor could not start.",
  engine_tool_mismatch:
    "The local tool list does not match this version of Tyller.",
  engine_startup_failed:
    "The CLI could not start or returned an incompatible response. Check its protocol and retry.",
  engine_launch_failed: "Tyller could not initialize the engine process.",
  engine_version_failed:
    "The CLI reported an unexpected version during startup.",
  engine_code_host_failed: "The agent could not start its tools.",
  engine_unavailable:
    "Check the CLI installation and verified launcher, or select another engine.",
  stale_context: "Settings changed. Review the engine and send a new message.",
  engine_operation_denied:
    "An operation was blocked. Check engine isolation before retrying.",
};
export function historyLabel(record: ChatRecord_Serialize, agents?: Agent[]) {
  const { item, engine, model } = record;
  const label = choiceLabel(agents ?? [], { agentId: engine, modelId: model });
  const [title, body] = describe(item, label);
  if (item.kind === "user") return [`You → ${label}`, body];
  if (
    engine === "kilo" &&
    item.kind === "turn" &&
    item.reason === "model_unavailable"
  )
    return [title, kiloUnavailable];
  if (item.kind === "turn" && item.reason === "quota_exhausted")
    return [title, rateLimitMessage(engine) ?? actions[item.reason]];
  if (item.kind === "turn" && item.reason)
    return [title, actions[item.reason] ?? body];
  return [title, body];
}

type Preview = Extract<ChatReply_Serialize, { kind: "preview" }>;
const stale = "The agent changed on another device. Review before sending.";
const sharingOptions: [boolean, string][] = [
  [true, "Recent conversation and tasks"],
  [false, "Start without prior context"],
];

export function EngineSelector(props: {
  liveContext?: import("@/core/bindings").TurnContext | null;
  fullAccess?: boolean;
  snapshot: ChatSnapshot_Serialize;
  disabled: boolean;
  request: (action: ChatAction) => Promise<ChatReply_Serialize>;
  refresh: () => void;
  access?: Access | null;
  triggerRef?: (button: HTMLButtonElement) => void;
  notReady?: boolean;
  onHold?: (hold: boolean) => void;
}) {
  let picker: HTMLButtonElement | undefined;
  const [review, setReview] = createSignal<{
    data: Preview;
    choice: Choice;
    stamp: string;
    opener?: HTMLButtonElement;
  }>();
  const [history, setHistory] = createSignal(true);
  const [memory, setMemory] = createSignal(true);
  const sharing = (): Sharing =>
    history()
      ? memory()
        ? "full"
        : "withoutNotes"
      : memory()
        ? "empty"
        : "emptyWithoutMemory";
  const [saving, setSaving] = createSignal(false);
  const [notice, setNotice] = createSignal("");
  const active = (): Choice =>
    props.access?.active ?? { agentId: props.snapshot.engine, modelId: null };
  const agents = () => props.access?.agents ?? [];
  const editable = () =>
    !props.snapshot.readOnly &&
    !!props.access?.rights.manage &&
    props.access.rights.send;
  const busy = () =>
    !!props.snapshot.activeTurn ||
    ["awaitingApproval", "queued", "running", "accepted"].includes(
      props.snapshot.state ?? "",
    );
  const required = () => !!props.snapshot.chats?.reviewRequired;
  const stamp = () =>
    JSON.stringify([
      props.snapshot.change.activationEpoch,
      props.snapshot.change.generation,
      props.access?.choiceRevision,
      // Consuming a same-agent pending model keeps the next recipient unchanged.
      props.access?.pending ?? active(),
      editable(),
    ]);
  const [expected, setExpected] = createSignal<Choice>();
  const blocked = () =>
    props.disabled || saving() || !!expected() || !editable();
  let previous = untrack(stamp);
  createEffect(stamp, (value) => {
    const selected = untrack(active);
    if (value === previous) return;
    previous = value;
    const target = untrack(() => props.access?.pending) ?? selected;
    const requested = untrack(expected);
    const own =
      requested &&
      untrack(editable) &&
      target.agentId === requested.agentId &&
      target.modelId === requested.modelId &&
      target.effort === requested.effort;
    setExpected(undefined);
    setReview(undefined);
    setNotice(own ? "" : stale);
  });
  createEffect(
    () =>
      (!!props.access?.pending &&
        props.access.pending.agentId !== active().agentId) ||
      !!expected() ||
      !!review() ||
      saving() ||
      required() ||
      notice() === stale,
    (hold) => {
      props.onHold?.(hold);
    },
  );
  function failed() {
    setExpected(undefined);
    setReview(undefined);
    setNotice(stale);
    props.refresh();
  }
  const alternative = () => {
    const access = props.access;
    if (
      !editable() ||
      !access ||
      access.pending ||
      access.choiceRevision ||
      props.snapshot.change.revision !== 0 ||
      props.snapshot.page.records.length ||
      busy() ||
      access.ready ||
      ![
        "agentDisabled",
        "launcherUnavailable",
        "installChanged",
        "loginRequired",
        "bridgeUnavailable",
      ].includes(access.reason ?? "")
    )
      return;
    return agents().find(
      (agent) => agent.available && agent.id !== active().agentId,
    );
  };
  async function select(choice: Choice, fresh = false, opener = picker) {
    if (
      blocked() ||
      !agents().some((a) => a.id === choice.agentId && a.available)
    )
      return;
    const before = stamp();
    const change = props.snapshot.change;
    setNotice("");
    setExpected(undefined);
    if (
      !required() &&
      !props.access?.pending &&
      choice.agentId === active().agentId &&
      choice.modelId === active().modelId &&
      choice.effort === active().effort
    ) {
      return;
    }
    setSaving(true);
    try {
      setExpected(choice);
      const data = await props.request({
        kind: "setChoice",
        engine: choice.agentId,
        model: choice.modelId,
        ...(choice.effort || active().effort || props.access?.pending?.effort
          ? {
              effort: choice.effort,
              choiceRevision: props.access?.choiceRevision,
            }
          : {}),
        generation: change.generation,
        revision: change.revision,
      });
      if (data.kind === "changed") {
        props.refresh();
        return;
      }
      setExpected(undefined);
      if (
        data.kind !== "preview" ||
        before !== stamp() ||
        busy() ||
        data.model !== choice.modelId
      )
        return failed();
      if (fresh && data.cursor === 0 && alternative()?.id === choice.agentId) {
        // The shortcut authorizes only an empty first handover, never sharing memory.
        setExpected(choice);
        const result = await props.request({
          kind: "confirmEngine",
          engine: choice.agentId,
          generation: change.generation,
          review: data.review,
          sharing: "emptyWithoutMemory",
        });
        if (result.kind !== "changed") return failed();
        props.refresh();
        return;
      }
      setHistory(!required());
      setMemory(!required());
      setReview({
        data,
        choice,
        stamp: before,
        opener,
      });
    } catch (error) {
      if (String(error).includes("continue_required")) {
        setExpected(undefined);
        setNotice(
          "Continue interrupted replies in Conversations or choose End reply in each affected chat before switching agents.",
        );
        props.refresh();
        return;
      }
      if (String(error).includes("effort_refused")) {
        setExpected(undefined);
        setNotice(
          "This thinking level is unavailable. Choose Default and try again.",
        );
        props.refresh();
      } else failed();
    } finally {
      setSaving(false);
    }
  }
  const renewing = () => review()?.choice.agentId === active().agentId;
  async function confirm() {
    const p = review();
    if (!p || blocked()) return;
    if (p.stamp !== stamp() || busy()) return failed();
    setSaving(true);
    setExpected(p.choice);
    try {
      const result = await props.request({
        kind: "confirmEngine",
        engine: p.choice.agentId,
        generation: props.snapshot.change.generation,
        review: p.data.review,
        sharing: sharing(),
      });
      if (result.kind !== "changed") return failed();
      setReview(undefined);
      props.refresh();
    } catch {
      failed();
    } finally {
      setSaving(false);
    }
  }
  return (
    <div class="min-w-0 max-w-full [overflow-wrap:anywhere] text-xs">
      <Show when={props.notReady}>
        <Readiness
          agent={name(props.snapshot.engine, agents())}
          access={props.access ?? undefined}
          snapshot={props.snapshot}
          refresh={props.refresh}
          first={alternative()}
          disabled={blocked()}
          choose={(id) => void select({ agentId: id, modelId: null }, true)}
        />
      </Show>
      <div class="flex min-w-0 items-center gap-1 max-sm:gap-0">
        <Show
          keyed
          when={editable() && stamp()}
          fallback={
            <span>
              {props.access?.pending ? "Next message · " : ""}
              {choiceLabel(agents(), props.access?.pending ?? active())} ·{" "}
              {props.snapshot.canAssign && props.access?.rights.send !== false
                ? "Changes not permitted"
                : "View only"}
            </span>
          }
        >
          {(_stamp) => (
            <AgentPicker
              fullAccess={props.fullAccess}
              triggerRef={(button) => {
                picker = button;
                props.triggerRef?.(button);
              }}
              agents={agents()}
              active={active()}
              next={props.access?.pending ?? null}
              busy={busy()}
              disabled={blocked()}
              select={select}
              discover={(engine, model) =>
                props.request({
                  ...(model ? { model } : {}),
                  kind: "listModels",
                  engine,
                  generation: props.snapshot.change.generation,
                })
              }
            />
          )}
        </Show>
        <ContextRing
          value={measuredWindow(
            props.snapshot,
            props.access,
            props.liveContext,
          )}
        />
      </div>
      <Show
        when={
          props.access?.pending &&
          props.access.pending.agentId !== active().agentId
        }
      >
        <p role="status">
          {!editable()
            ? "A Space manager must confirm the next agent."
            : busy()
              ? "Review after this reply."
              : "Review the next agent before sending."}
        </p>
      </Show>
      <Show when={required()}>
        <p role="status">
          Another session approved this context.{" "}
          <Show when={editable()} fallback="Ask a Space manager to review it.">
            <Button
              disabled={blocked() || busy() || props.notReady}
              onClick={(event) =>
                void select(active(), false, event.currentTarget)
              }
            >
              Review context
            </Button>
          </Show>
        </p>
      </Show>
      <Show when={expected() && !review()}>
        <p role="status">Waiting for the agent change…</p>
      </Show>
      <Show when={notice()}>
        <p role="alert">{notice()}</p>
        <Show when={props.access?.rights.send}>
          <Button variant="ghost" onClick={() => setNotice("")}>
            Keep current choice
          </Button>
        </Show>
      </Show>
      <Show keyed when={review()}>
        {(p) => (
          <Dialog
            returnFocus={p.opener}
            title={`${renewing() ? "Review context for" : "Switch to"} ${choiceLabel(agents(), p.choice)}`}
            onDismiss={() => {
              if (!saving()) setReview(undefined);
            }}
            description="Choose what to share with your next message in this chat."
          >
            <div class="context-review grid min-w-0 grid-cols-1 gap-1.5 text-xs">
              <For each={sharingOptions}>
                {([value, label]) => (
                  <label class="flex items-center gap-2">
                    <Radio
                      name="sharing"
                      disabled={saving()}
                      checked={history() === value}
                      onChange={() => setHistory(value)}
                    />
                    {label}
                  </label>
                )}
              </For>
              <label class="flex items-center gap-2">
                <Checkbox
                  checked={memory()}
                  disabled={saving()}
                  onCheckedChange={setMemory}
                />
                Include memory
              </label>
              <p class="text-koma-dim">
                Applies to the first message only. Instructions are always
                included.
              </p>
              <Disclosure summary="Show context">
                <pre class="max-h-52 overflow-auto whitespace-pre-wrap [overflow-wrap:anywhere]">
                  {(history()
                    ? memory()
                      ? p.data.full
                      : p.data.without_notes
                    : memory()
                      ? p.data.empty
                      : p.data.empty_without_memory) ||
                    "No previous context."}
                </pre>
              </Disclosure>
              <div class="flex flex-wrap gap-1">
                <Button disabled={blocked()} onClick={() => void confirm()}>
                  {renewing() ? "Confirm context" : "Confirm switch"}
                </Button>
                <Button
                  variant="ghost"
                  disabled={saving()}
                  onClick={() => setReview(undefined)}
                >
                  Cancel
                </Button>
              </div>
            </div>
          </Dialog>
        )}
      </Show>
    </div>
  );
}
