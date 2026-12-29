import type { ChatAccess_Serialize } from "@/core/bindings";
import { Button } from "@/ui/button";
import { createSignal, Show } from "solid-js";
import { errorText } from "../approveGroup";
import type { WorkerSession } from "../WorkerPanel";
import type { HistoryEntry } from "./history";

// The host refuses control and direction characters in a title or note.
function clip(text: string, max: number) {
  const line = [...text.replace(/[\s\p{C}]+/gu, " ").trim()];
  return line.length > max ? `${line.slice(0, max - 1).join("")}…` : line.join("");
}

/** The task a person makes of one request: its first line, then its words. */
export function trackedTask(request: string) {
  const title = clip(request.trim().split("\n")[0], 80);
  const note = clip(request, 240);
  return { title, note: note === title ? "" : note };
}

/** Says when the Coordinator cannot record tasks, and offers to track a reply the host marked. */
export function TaskTracking(props: {
  access: ChatAccess_Serialize;
  session?: WorkerSession;
  spaceId: string;
  epoch: number;
  latest?: HistoryEntry;
  setup?: () => void;
}) {
  const [saving, setSaving] = createSignal(false);
  // Signals settle after the event, so a double click needs a plain flag.
  let pending = false;
  const [saved, setSaved] = createSignal<{ turn: string; task: number }>();
  const [error, setError] = createSignal<{ turn: string; text: string }>();
  // The host marks only a completed turn, so its reason is enough.
  const turn = () =>
    (props.latest?.reason === "untracked" && props.latest.user?.trim() && props.latest.record.turn) || undefined;
  // The host forgets request ids when it restarts, the task list does not.
  const known = () => {
    const row = props.latest;
    if (!turn() || !row) return;
    if (saved()?.turn === turn()) return saved()?.task;
    const { title } = trackedTask(row.user ?? "");
    return props.session?.catalog?.()?.tasks?.find(
      (task) => task.title === title && (task.createdAt ?? 0) >= row.record.timestampMs,
    )?.id;
  };
  const ready = () => !!(props.epoch && props.session?.props.bootId && props.session.catalog?.()?.tasks);

  async function track() {
    const id = turn();
    const session = props.session;
    const bootId = session?.props.bootId;
    if (!id || !session || !bootId || pending || known()) return;
    pending = true;
    setSaving(true);
    setError(undefined);
    try {
      const reply = await session.send({
        kind: "addTask",
        spaceId: props.spaceId,
        activationEpoch: props.epoch,
        bootId,
        requestId: `chat-${id}`,
        ...trackedTask(props.latest?.user ?? ""),
      });
      // Other actions answer with a different `added`: the options per agent.
      if (typeof reply.added === "number") setSaved({ turn: id, task: reply.added });
    } catch (cause) {
      setError({ turn: id, text: errorText(cause) });
    } finally {
      pending = false;
      setSaving(false);
    }
  }

  return (
    <>
      <Show when={!props.access.rights.terminalMcp}>
        <div role="status" aria-label="Task tracking" class="flex flex-wrap items-center gap-2 py-1 text-koma-dim">
          <span>
            Tasks are off for the Coordinator.
            {props.setup ? "" : " Ask a Space manager to turn them on."}
          </span>
          <Show when={props.setup}>
            <Button size="sm" variant="outline" class="max-sm:min-h-11" onClick={() => props.setup?.()}>Turn on</Button>
          </Show>
        </div>
      </Show>
      <Show when={ready() && turn()}>
        <div role="status" aria-label="Untracked reply" class="flex flex-wrap items-center gap-2 py-1 text-koma-dim">
          <Show when={known()} fallback={
            <>
              <span>The last request has no task.</span>
              <Button size="sm" variant="outline" class="max-sm:min-h-11" disabled={saving()} onClick={() => void track()}>
                Track as task
              </Button>
            </>
          }>
            {(task) => <span>Tracked as task #{task()}</span>}
          </Show>
          <Show when={error()?.turn === turn() && error()}>
            {(value) => <span role="alert">{value().text}</span>}
          </Show>
        </div>
      </Show>
    </>
  );
}
