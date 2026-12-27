import { Dialog } from "@/ui/dialog";
import { Select } from "@/ui/select";
import { createSignal, Show } from "solid-js";
import type {
  ChatAction,
  ChatEngine,
  ChatRecord_Serialize,
  ChatReply_Serialize,
  ChatSnapshot_Serialize,
  Sharing,
} from "@/core/bindings";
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
  model_unavailable: "Model not available for this CLI. Clear the Coordinator model setting to use the CLI default.",
  engine_bridge_missing: "The bundled tyller-cli executable is missing or cannot run.",
  engine_bridge_spawn: "Tyller could not start the bundled tyller-cli bridge.",
  engine_bridge_failed: "The private tyller-cli bridge handshake failed.",
  engine_grant_failed: "Tyller could not authorize agent commands for this turn.",
  engine_stage_failed: "Tyller could not prepare the isolated engine directory.",
  engine_spawn_failed: "The Python 3 engine supervisor could not start.",
  engine_startup_failed: "The engine did not complete its startup handshake.",
  engine_launch_failed: "Tyller could not initialize the engine process.",
  engine_version_failed: "The CLI reported an unexpected version during startup.",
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
export function EngineSelector(props: {
  snapshot: ChatSnapshot_Serialize;
  catalog: ChatEngine[];
  disabled: boolean;
  request: (action: ChatAction) => Promise<ChatReply_Serialize>;
  refresh: () => void;
}) {
  const [preview, setPreview] = createSignal<{
    data: Preview;
    engine: ChatEngine;
    generation: number;
  }>();
  const [sharing, setSharing] = createSignal<Sharing>("withoutNotes");
  const [pending, setPending] = createSignal(false);
  const [notice, setNotice] = createSignal("");
  const options = () => engines(props.catalog.map((id) => ({ id })));
  const blocked = () =>
    props.disabled ||
    pending() ||
    props.snapshot.readOnly ||
    !!props.snapshot.activeTurn ||
    ["awaitingApproval", "queued", "running", "accepted"].includes(
      props.snapshot.state ?? "",
    );
  const current = () =>
    preview()?.generation === props.snapshot.change.generation
      ? preview()
      : undefined;
  async function select(engine: ChatEngine) {
    if (blocked() || !options().includes(engine)) return;
    const generation = props.snapshot.change.generation;
    setPending(true);
    setNotice("");
    setPreview(undefined);
    try {
      const data = await props.request({
        kind: "selectEngine",
        engine,
        generation,
      });
      if (data.kind !== "preview") throw Error();
      setSharing("withoutNotes");
      setPreview({ data, engine, generation });
    } catch {
      setNotice(
        "Preview unavailable. Check Manage access and wait for pending turns or approvals.",
      );
    } finally {
      setPending(false);
    }
  }
  async function confirm() {
    const p = current();
    if (!p || blocked()) return;
    setPending(true);
    try {
      const result = await props.request({
        kind: "confirmEngine",
        engine: p.engine,
        generation: p.generation,
        review: p.data.review,
        sharing: sharing(),
      });
      if (result.kind !== "changed") throw Error();
    } catch {
      setNotice("Switch not confirmed. Refresh and review the context again.");
    } finally {
      setPending(false);
      setPreview(undefined);
      props.refresh();
    }
  }
  return (
    <div class="min-w-0">
      <Show when={options().some((e) => e !== props.snapshot.engine)} fallback={<span>{name(props.snapshot.engine)}</span>}>
        <Select<ChatEngine>
          label="Chat engine"
          value={props.snapshot.engine}
          disabled={blocked()}
          options={[...new Set([props.snapshot.engine, ...options()])].map(value => ({
            value, label: name(value),
          }))}
          onChange={(value) => {
            if (value !== props.snapshot.engine) void select(value);
          }}
        />
      </Show>
      <Show when={notice()}>
        <p role="alert">{notice()}</p>
      </Show>
      <Show when={current()}>
        {(p) => (
          <Dialog
            title={`Switch to ${name(p().engine)} · ${p().data.model ?? "default model"}`}
            onDismiss={() => { if (!pending()) setPreview(undefined); }}
            description="Your next message will include the context you choose here."
          >
            <div class="grid min-w-0 gap-3 text-xs">
            <label>
              <input
                type="checkbox"
                disabled={pending() || sharing() === "empty"}
                checked={sharing() === "full"}
                onChange={(e) =>
                  setSharing(e.currentTarget.checked ? "full" : "withoutNotes")
                }
              />{" "}
              Include approved notes
            </label>
            <label>
              <input
                type="checkbox"
                disabled={pending()}
                checked={sharing() === "empty"}
                onChange={(e) =>
                  setSharing(e.currentTarget.checked ? "empty" : "withoutNotes")
                }
              />{" "}
              Start with empty context
            </label>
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
                Confirm switch to {name(p().engine)}
              </Button>
              <Button
                variant="ghost"
                disabled={pending()}
                onClick={() => setPreview(undefined)}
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
