import type {
  ChatAction,
  ChatRecord_Serialize,
  ChatReply_Serialize,
  WakeStatus_Serialize,
} from "@/core/bindings";
import { Button } from "@/ui/button";
import { Checkbox } from "@/ui/checkbox";
import { Disclosure } from "@/ui/disclosure";
import { NumberInput } from "@/ui/number-input";
import { Switch } from "@/ui/switch";
import { createSignal, For, Show } from "solid-js";
import type { TaskItem } from "../workerSessionModel";

export function wakeLabel(record: ChatRecord_Serialize) {
  if (record.source === "automatic" && record.item.kind === "user")
    return "Automatic turn";
  if (record.source === "bot" && !record.turn && record.item.kind === "worker")
    return "Automatic turns";
}

/** What a turn of the host was about, without its standing instruction to the agent. */
export function wakeText(text: string) {
  return text
    .replace(/^(?:Automatic turn|Worker update) · /, "")
    .replace(/ ?\. Review current work and follow up where needed\.$/, "")
    .replace(/(^| · )0 (?:worker|task) updates(?= · |$)/g, "")
    .replace(/^ · /, "")
    .replace(/\b1 (worker|task) updates/g, "1 $1 update");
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
  const disabled = () => busy() || props.disabled;
  const mode = () => {
    if (status().paused?.endsWith("limit reached")) return "Paused until the limit has room, then it goes on by itself.";
    if (status().paused) return "Paused. Tyller asks you about open work.";
    if (!status().enabled && !status().follow?.enabled) return "Off. Tyller asks you about open work.";
    if (!left()) return "No turns left. Reports wait until there is room.";
    return status().enabled ? "Reports are reviewed together in one turn." : "Each report gets its own review.";
  };
  const turns = () => {
    if (status().paused) return `paused · ${status().paused}`;
    if (status().enabled) return "on";
    return status().follow?.enabled ? "for worker reports" : "off";
  };
  const left = () => Math.max(0, Math.min(status().hourly - status().hourUsed, status().daily - status().dayUsed));
  function stop() {
    const { hourly, daily, enabled, follow } = status();
    const { generation } = props;
    const actions: ChatAction[] = [];
    if (follow?.enabled) actions.push({ kind: "configureFollow", enabled: false, generation });
    if (enabled) actions.push({ kind: "configureWake", enabled: false, hourly, daily, generation });
    void submit(...actions);
  }
  async function submit(...actions: ChatAction[]) {
    if (disabled()) return;
    setFailed(false);
    setBusy(true);
    try {
      for (const action of actions)
        if ((await props.request(action)).kind !== "changed") throw Error();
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
      {(follow)=><label class="flex min-h-7 items-center gap-2 text-xs pointer-coarse:min-h-11">
        <Switch size="sm" role="checkbox" checked={follow().enabled} disabled={disabled()} onCheckedChange={enabled => void submit({kind:"configureFollow", enabled, generation:props.generation})} />
        Automatically review delegated worker reports
      </label>}
    </Show>
    <p class="text-[11px]/4 text-koma-dim">
      {mode()} {left()} automatic {left() === 1 ? "turn" : "turns"} left now. Each review uses one model turn. Workers have their own usage.
    </p>
    <Show when={status().canManage && (status().enabled || status().follow?.enabled)}>
      <Button class="self-start" size="sm" variant="outline" disabled={disabled()} onClick={stop}>Stop automatic reviews</Button>
    </Show>
    <Show when={status().canManage && status().tidy != null}>
      <label class="flex min-h-7 items-center gap-2 text-xs pointer-coarse:min-h-11">
        <Switch size="sm" role="checkbox" checked={!!status().tidy} disabled={disabled()} onCheckedChange={enabled => void submit({kind:"configureTidy", enabled, generation:props.generation})} />
        Automatically tidy old memory notes
      </label>
    </Show>
    <Disclosure class="text-xs" summaryClass="min-h-7 pointer-coarse:min-h-11" summary={<>Automatic turns {turns()}
        {" · "}{status().hourUsed} of {status().hourly} this hour
        {" · "}{status().dayUsed} of {status().daily} in 24 hours</>}>
      <Show when={status().canManage && (props.canAssign || status().enabled)}>
        <form
          class="flex flex-wrap items-center gap-2 py-2"
          onSubmit={(event) => {
            event.preventDefault();
            const fields = new FormData(event.currentTarget);
            void submit({
              kind: "configureWake",
              enabled: fields.has("enabled"),
              hourly: Number(fields.get("hourly")),
              daily: Number(fields.get("daily")),
              generation: props.generation,
            });
          }}
        >
          <label class="flex items-center gap-2 basis-full">
            <For each={[status().enabled]}>{enabled => <Checkbox name="enabled" defaultChecked={enabled} />}</For>
            {" "}Enable automatic turns
          </label>
          <label class="flex items-center gap-2">Per hour{" "}
            <NumberInput name="hourly" required min="1" max="120" value={status().hourly} />
          </label>
          <label class="flex items-center gap-2">Per day{" "}
            <NumberInput name="daily" required min="1" max="1000" value={status().daily} />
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
    </Disclosure>
    <Show when={failed()}>
      <p role="alert" class="text-xs">Could not apply changes. Check permissions and the latest task state.</p>
    </Show></>
  );
}
