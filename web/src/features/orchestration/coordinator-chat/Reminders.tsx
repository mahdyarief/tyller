import type { ChatAction, ChatReply_Serialize, ReminderStatus } from "@/core/bindings";
import { Button } from "@/ui/button";
import { createSignal, For, Show } from "solid-js";

/** "today 17:00", or with the date when it is another day. */
export function reminderTime(due: number, now = Date.now()) {
  const at = new Date(due * 1000);
  const time = at.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  return at.toDateString() === new Date(now).toDateString()
    ? `today ${time}`
    : `${at.toLocaleDateString([], { day: "numeric", month: "short" })} ${time}`;
}

/** What Tyller will remind the owner of, once and without a model turn. */
export function Reminders(props: {
  items: readonly ReminderStatus[];
  canCancel: boolean;
  request: (action: ChatAction) => Promise<ChatReply_Serialize>;
  refresh: () => void;
}) {
  const [busy, setBusy] = createSignal(false);
  const [failed, setFailed] = createSignal(false);
  async function cancel({ task, revision }: ReminderStatus) {
    setBusy(true);
    setFailed(false);
    try {
      await props.request({ kind: "remind", task, revision, due: 0, reason: "" });
    } catch {
      setFailed(true);
    } finally {
      setBusy(false);
      props.refresh();
    }
  }
  return (
    <Show when={props.items.length}>
      <section aria-label="Reminders" class="mx-auto flex w-full max-w-3xl flex-col gap-1 text-xs">
        <For each={props.items} keyed={(item) => item.task}>
          {(item) => (
            <div class="flex min-w-0 items-center gap-2 rounded-md border border-koma-border px-2 py-1">
              <span class="min-w-0 flex-1 [overflow-wrap:anywhere]">
                Task #{item().task} · {item().reason}{" "}
                <span class={item().told ? "text-amber-600 dark:text-amber-400" : "text-koma-dim"}>
                  {item().told ? "Due now" : `Reminds you ${reminderTime(item().due)}`}
                </span>
              </span>
              <Show when={props.canCancel}>
                <Button size="sm" variant="ghost" disabled={busy()}
                  aria-label={`${item().told ? "Dismiss" : "Cancel"} reminder for task #${item().task}`}
                  onClick={() => void cancel(item())}>
                  {item().told ? "Dismiss" : "Cancel"}
                </Button>
              </Show>
            </div>
          )}
        </For>
        <Show when={failed()}>
          <p role="alert">Could not cancel the reminder. Try again.</p>
        </Show>
      </section>
    </Show>
  );
}
