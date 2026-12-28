import { Switch } from "@/ui/switch";
import { Checkbox } from "@/ui/checkbox";
import { createSignal, For, Show } from "solid-js";
import type {
  ChatAction,
  ChatRecord_Serialize,
  ChatReply_Serialize,
  WakeStatus_Serialize,
} from "@/core/bindings";
import { Button } from "@/ui/button";
import type { TaskItem } from "../workerSessionModel";

export function wakeLabel(record: ChatRecord_Serialize) {
  if (record.source === "automatic" && record.item.kind === "user")
    return "Automatic turn";
  if (record.source === "bot" && !record.turn && record.item.kind === "worker")
    return "Automatic turns";
}

export function WakeSettings(props: {
  status: WakeStatus_Serialize;
  generation: number;
  canAssign: boolean;
  tasks?: readonly TaskItem[];
  disabled: boolean;
  request: (action: ChatAction) => Promise<ChatReply_Serialize>;
  refresh: () => void;
}) {
  const [busy, setBusy] = createSignal(false);
  const [failed, setFailed] = createSignal(false);
  const status = () => props.status;
  const [enabled, setEnabled] = createSignal<boolean>();
  const disabled = () => busy() || props.disabled;
  async function submit(action: ChatAction) {
    if (disabled()) return;
    setFailed(false);
    setBusy(true);
    try {
      if ((await props.request(action)).kind !== "changed") throw Error();
      if (action.kind === "configureWake") setEnabled(undefined);
    } catch {
      setFailed(true);
    } finally {
      setBusy(false);
      props.refresh();
    }
  }
  return (
    <>
    <Show when={status().canManage && status().follow}>
      {(follow)=><label class="flex items-center gap-2 text-xs">
        <Switch size="sm" role="checkbox" checked={follow().enabled} disabled={disabled()} onCheckedChange={enabled => void submit({kind:"configureFollow", enabled, generation:props.generation})} />
        Automatically review delegated worker reports
      </label>}
    </Show>
    <details class="text-sm">
      <summary class="cursor-pointer">
        Automatic turns {status().paused ? `paused · ${status().paused}` : status().enabled ? "on" : "off"}
        {" · "}{status().hourUsed} of {status().hourly} this hour
        {" · "}{status().dayUsed} of {status().daily} in 24 hours
      </summary>
      <Show when={status().canManage && (props.canAssign || status().enabled)}>
        <form
          class="flex flex-wrap items-center gap-2 py-2"
          onSubmit={(event) => {
            event.preventDefault();
            const fields = new FormData(event.currentTarget);
            void submit({
              kind: "configureWake",
              enabled: enabled() ?? fields.has("enabled"),
              hourly: Number(fields.get("hourly")),
              daily: Number(fields.get("daily")),
              generation: props.generation,
            });
          }}
        >
          <label class="flex items-center gap-2">
            <Checkbox name="enabled" checked={enabled() ?? status().enabled} onCheckedChange={setEnabled} />
            {" "}Enable automatic turns
          </label>
          <label>Per hour{" "}
            <input class="w-16" name="hourly" type="number" required min="1" max="120" value={status().hourly} />
          </label>
          <label>Per day{" "}
            <input class="w-16" name="daily" type="number" required min="1" max="1000" value={status().daily} />
          </label>
          <Button type="submit" size="sm" disabled={disabled()}>
            {status().paused ? "Apply and resume if enabled" : "Apply"}
          </Button>
        </form>
      </Show>
      <Show when={status().enabled && !status().paused && props.canAssign}>
        <div class="flex flex-wrap gap-1">
          <For each={props.tasks?.filter((t) => t.status !== "done" && t.status !== "canceled")} keyed={(t) => t.id}>
            {(task) => (
              <Button size="sm" variant="outline" disabled={disabled()}
                onClick={() => void submit({
                  kind: "assignWake",
                  task: task().id,
                  revision: task().revision,
                  generation: props.generation,
                })}>
                Assign #{task().id} to bot · {task().title}
              </Button>
            )}
          </For>
        </div>
      </Show>
      <Show when={failed()}>
        <p role="alert">Could not apply changes. Check permissions and the latest task state.</p>
      </Show>
    </details></>
  );
}
