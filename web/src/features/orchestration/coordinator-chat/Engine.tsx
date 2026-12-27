import type {
  ChatAccess_Serialize as Access,
  ChatChoice_Serialize as Choice,
  ChatAgent_Serialize as Agent,
  ChatChanged,
  ChatAction,
  ChatEngine,
  ChatRecord_Serialize,
  ChatReply_Serialize,
  ChatSnapshot_Serialize,
  Sharing,
} from "@/core/bindings";
import type { Team } from "../workerSessionModel";
import { AgentPicker, choiceLabel } from "./AgentPicker";
import { Dialog } from "@/ui/dialog";
import { createSignal, createEffect, For, Show, untrack } from "solid-js";
import { Button } from "@/ui/button";
import { describe } from "./history";

export function engines(profiles: { id: string }[]) {
  return profiles
    .map((p) => p.id)
    .filter((id): id is ChatEngine => id === "codex" || id === "claude");
}
export function name(engine: ChatEngine) {
  return engine === "claude" ? "Claude Code" : "Codex";
}
const actions: Record<string, string> = {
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
  engine_startup_failed: "The engine did not complete its startup handshake.",
  engine_launch_failed: "Tyller could not initialize the engine process.",
  engine_version_failed:
    "The CLI reported an unexpected version during startup.",
  engine_code_host_failed: "Codex could not start codex-code-mode-host.",
  engine_unavailable:
    "Check the CLI installation and verified launcher, or select another engine.",
  stale_context: "Settings changed. Review the engine and send a new message.",
  engine_operation_denied:
    "An operation was blocked. Check engine isolation before retrying.",
};
export function historyLabel(record: ChatRecord_Serialize) {
  const { item, engine, model } = record;
  const provider = name(engine);
  const label = `${provider} · ${model || "default model"}`;
  const [title, body] = describe(item);
  if (item.kind === "assistant") return [title?.replace("Codex", label), body];
  if (item.kind === "user") return [`You → ${label}`, body];
  if (item.kind === "engineChanged") return [title, label];
  if (item.kind === "turn" && item.reason)
    return [title, actions[item.reason] ?? body];
  return [title, body];
}

type Preview = Extract<ChatReply_Serialize, { kind: "preview" }>;
type Changed = Extract<ChatReply_Serialize, { kind: "changed" }>;
const stale = "The agent changed on another device. Review before sending.";
const sharingOptions: [Sharing, string][] = [
  ["withoutNotes", "Recent conversation and tasks"],
  ["full", "Also include approved notes"],
  ["empty", "Start without prior context"],
];

// Before setChoice, only an idle change to another CLI default can be sent.
// Busy choices stay local for review. Never translate a model into a CLI default.
export function idleChoice(
  snapshot: ChatSnapshot_Serialize,
  access: Access | undefined,
  request: (action: ChatAction) => Promise<ChatReply_Serialize>,
) {
  if (!access || access.pending || snapshot.activeTurn ||
    ["awaitingApproval", "queued", "running", "accepted"].includes(snapshot.state ?? "") ||
    access.active.modelId || access.agents.some(a => a.models.length)) return;
  return async (choice: Choice, expected: ChatChanged) => {
    if (choice.modelId !== null || choice.agentId === snapshot.engine ||
      expected.activationEpoch !== snapshot.change.activationEpoch ||
      expected.generation !== snapshot.change.generation ||
      expected.revision !== snapshot.change.revision) throw Error();
    return selectAgent(request, choice, expected);
  };
}

async function selectAgent(
  request: (action: ChatAction) => Promise<ChatReply_Serialize>,
  choice: Choice,
  expected: ChatChanged,
) {
  const reply = await request({ kind: "selectEngine", engine: choice.agentId, generation: expected.generation });
  if (reply.kind !== "changed" && reply.kind !== "preview") throw Error();
  return reply;
}

export function EngineSelector(props: {
  snapshot: ChatSnapshot_Serialize;
  catalog: ChatEngine[];
  disabled: boolean;
  request: (action: ChatAction) => Promise<ChatReply_Serialize>;
  refresh: () => void;
  access?: Access | null;
  legacyCoordinator?: Team["coordinator"];
  choose?: (
    choice: Choice,
    expected: ChatChanged,
  ) => Promise<Preview | Changed>;
  onHold?: (hold: boolean) => void;
}) {
  const [review, setReview] = createSignal<{
    data: Preview;
    choice: Choice;
    stamp: string;
  }>();
  const [sharing, setSharing] = createSignal<Sharing>("withoutNotes");
  const [saving, setSaving] = createSignal(false);
  const [notice, setNotice] = createSignal("");
  const [later, setLater] = createSignal<Choice>();
  const legacyModel = (id: ChatEngine) =>
    (props.legacyCoordinator?.provider ?? "codex") === id
      ? props.legacyCoordinator?.model || null
      : null;
  const active = (): Choice =>
    props.access?.active ?? {
      agentId: props.snapshot.engine,
      modelId: legacyModel(props.snapshot.engine),
    };
  const next = () => later() ?? props.access?.pending ?? null;
  const agents = (): Agent[] =>
    props.access?.agents ??
    [...new Set([props.snapshot.engine, ...props.catalog])].map((id) => ({
      id,
      label: name(id),
      models: [legacyModel(id)].flatMap((model) =>
        model ? [{ id: model, label: model }] : [],
      ),
      available:
        id === props.snapshot.engine
          ? props.snapshot.available
          : props.catalog.includes(id),
      reason: null,
    }));
  const editable = () =>
    !props.snapshot.readOnly &&
    (props.access
      ? props.access.rights.manage && props.access.rights.send
      : props.snapshot.canAssign && props.catalog.length > 0);
  const busy = () =>
    !!props.snapshot.activeTurn ||
    ["awaitingApproval", "queued", "running", "accepted"].includes(
      props.snapshot.state ?? "",
    );
  const stamp = () =>
    JSON.stringify([
      props.snapshot.change.activationEpoch,
      props.snapshot.change.generation,
      active(),
      props.access?.pending,
      editable(),
    ]);
  const blocked = () => props.disabled || saving() || !editable();
  const [expected, setExpected] = createSignal<Choice>();
  const remembered = new Map<ChatEngine, Choice>();
  let previous = untrack(stamp);
  createEffect(stamp, (value) => {
    const selected = untrack(active);
    remembered.set(selected.agentId, selected);
    if (value === previous) return;
    previous = value;
    const target = untrack(() => props.access?.pending) ?? selected;
    const requested = untrack(expected);
    const own =
      requested &&
      untrack(editable) &&
      target.agentId === requested.agentId &&
      target.modelId === requested.modelId;
    setExpected(undefined);
    setReview(undefined);
    setLater(undefined);
    setNotice(own ? "" : stale);
  });
  createEffect(
    () =>
      (!!props.access?.pending && props.access.pending.agentId !== active().agentId) ||
      !!expected() || !!later() || !!review() || saving() || notice() === stale,
    (hold) => { props.onHold?.(hold); },
  );
  function failed() {
    setExpected(undefined);
    setReview(undefined);
    setLater(undefined);
    setNotice(stale);
    props.refresh();
  }
  async function select(choice: Choice) {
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
      !props.access?.pending &&
      choice.agentId === active().agentId &&
      choice.modelId === active().modelId
    ) {
      setLater(undefined);
      return;
    }
    if (!props.choose && busy()) {
      setLater(choice);
      return;
    }
    if (!props.choose && choice.agentId === active().agentId) {
      setNotice("Update Tyller to change this model.");
      return;
    }
    const choose = props.choose;
    setSaving(true);
    try {
      setExpected(choice);
      const data = choose
        ? await choose(choice, change)
        : await selectAgent(props.request, choice, change);
      if (data.kind === "changed") {
        setLater(undefined);
        props.refresh();
        return;
      }
      setExpected(undefined);
      if (
        data.kind !== "preview" ||
        before !== stamp() ||
        busy() ||
        (choose && data.model !== choice.modelId)
      )
        return failed();
      setSharing("withoutNotes");
      setReview({
        data,
        choice: { ...choice, modelId: data.model ?? null },
        stamp: before,
      });
    } catch {
      failed();
    } finally {
      setSaving(false);
    }
  }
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
      setLater(undefined);
      props.refresh();
    } catch {
      failed();
    } finally {
      setSaving(false);
    }
  }
  return (
    <div class="min-w-0 max-w-full text-xs">
      <Show
        keyed
        when={editable() && stamp()}
        fallback={
          <span>
            {choiceLabel(agents(), active())} ·{" "}
            {props.snapshot.canAssign && props.access?.rights.send !== false
              ? "Changes not permitted"
              : "View only"}
          </span>
        }
      >
        {(_stamp) => (
          <AgentPicker
            remembered={remembered}
            agents={agents()}
            active={active()}
            next={next()}
            busy={busy()}
            disabled={blocked()}
            reviewLater={busy() && !props.choose}
            legacyLabel={
              !props.access && !active().modelId
                ? `Chat engine ${name(active().agentId)}`
                : undefined
            }
            select={select}
            refresh={props.refresh}
          />
        )}
      </Show>
      <Show when={props.access?.pending && props.access.pending.agentId !== active().agentId}>
        <p role="status">{busy() ? "Review after this reply." : "Review the next agent before sending."}</p>
      </Show>
      <Show when={later()}>
        <p role="status">
          {busy() ? "Review after this reply" : "Review before sending."}
        </p>
      </Show>
      <Show when={expected() && !review()}><p role="status">Waiting for the agent change…</p></Show>
      <Show when={notice()}>
        <p role="alert">{notice()}</p>
      </Show>
      <Show when={review()}>
        {(p) => (
          <Dialog
            title={`Switch to ${choiceLabel(agents(), p().choice)}`}
            onDismiss={() => {
              if (!saving()) setReview(undefined);
            }}
            description="Choose what to share with your next message."
          >
            <div class="grid min-w-0 gap-3 text-xs">
              <For each={sharingOptions}>
                {([value, label]) => (
                  <label class="flex items-center gap-2 max-sm:min-h-11">
                    <input
                      type="radio"
                      name="sharing"
                      disabled={saving()}
                      checked={sharing() === value}
                      onChange={() => setSharing(value)}
                    />
                    {label}
                  </label>
                )}
              </For>
              <details>
                <summary class="cursor-pointer">Show context</summary>
                <pre class="max-h-52 overflow-auto whitespace-pre-wrap [overflow-wrap:anywhere]">
                  {sharing() === "empty"
                    ? "No previous context."
                    : sharing() === "full"
                      ? p().data.full
                      : p().data.without_notes}
                </pre>
              </details>
              <div class="flex flex-wrap gap-2">
                <Button disabled={blocked()} onClick={() => void confirm()}>
                  Confirm switch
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
