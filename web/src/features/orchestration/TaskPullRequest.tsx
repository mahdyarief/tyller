import type { ChatAction, ChatReply_Serialize, PullStatus, ReminderStatus } from "@/core/bindings";
import { checksName, stateName } from "@/features/github/lib/words";
import { Button } from "@/ui/button";
import { IconButton } from "@/ui/icon-button";
import { Popover } from "@/ui/popover";
import { Refresh01Icon } from "@hugeicons/core-free-icons";
import { createMemo, createSignal, For, Show } from "solid-js";
import { reminderTime } from "./coordinator-chat/Reminders";
import { StatusCount } from "./coordinator-chat/StatusCount";
import {
  type CheckTask as Item,
  type PullRow as Row,
  pullRows,
} from "./taskChecks";
export { pullRows } from "./taskChecks";

/** Reads a pull request when asked. Tyller gets no events, so it promises no watch. */
export function TaskPullRequest(props: {
  tasks: readonly Item[];
  seen: readonly PullStatus[];
  reminders: readonly ReminderStatus[];
  canAct: boolean;
  request: (action: ChatAction) => Promise<ChatReply_Serialize>;
  refresh: () => void;
}) {
  const rows = createMemo(() => pullRows(props.tasks, props.seen));
  const [busy, setBusy] = createSignal(false);
  const [failed, setFailed] = createSignal("");
  async function act(action: ChatAction, problem: string) {
    setBusy(true);
    setFailed("");
    try {
      await props.request(action);
    } catch {
      setFailed(problem);
    } finally {
      setBusy(false);
      props.refresh();
    }
  }
  const about = (row: Row) => {
    const seen = row.seen;
    if (!seen) return "Not read yet";
    const checks = seen.checks ? `, checks: ${checksName[seen.checks].toLowerCase()}` : "";
    return `${stateName[seen.state]}${checks} at ${seen.head.slice(0, 7)}, read ${reminderTime(seen.at)}`;
  };
  const reminded = (row: Row) => props.reminders.some((item) => item.task === row.task.id && !item.told);
  return (
    <Show when={rows().length}>
      <Popover label="Pull requests" class="w-80 max-w-[calc(100vw-2rem)] p-2 text-xs"
        trigger={({ id, open, toggle }) => (
          <StatusCount id={id} open={open()} toggle={toggle}>
            {rows().length === 1 ? "1 pull request" : `${rows().length} pull requests`}
          </StatusCount>
        )}>
        {() => (
          <div class="flex flex-col gap-2">
            <For
              each={rows()}
              keyed={(row) => JSON.stringify([row.task.id, row.link])}
            >
              {(row) => (
                <div class="flex min-w-0 flex-col gap-1">
                  <p class="[overflow-wrap:anywhere]">
                    Task #{row().task.id} · #{row().number} <span class="text-koma-dim">{about(row())}</span>
                  </p>
                  <Show when={props.canAct}>
                    <div class="flex flex-wrap gap-1">
                      <IconButton label={`Refresh pull request #${row().number}`} icon={Refresh01Icon} disabled={busy()}
                        onClick={() => void act({ kind: "readPull", task: row().task.id, link: row().link },
                          "GitHub could not be read. Try again.")} />
                      <Button size="sm" variant="ghost" disabled={busy() || reminded(row())}
                        aria-label={`Remind me of pull request #${row().number} in 1 hour`}
                        onClick={() => void act({
                          kind: "remind", task: row().task.id, revision: row().task.revision,
                          due: Math.floor(Date.now() / 1000) + 3600, reason: `Pull request #${row().number}`,
                        }, "The reminder was not set. Try again.")}>
                        {reminded(row()) ? "Reminder set" : "Remind me in 1 hour"}
                      </Button>
                    </div>
                  </Show>
                </div>
              )}
            </For>
            <p class="text-koma-dim">Tyller does not watch GitHub. It reads a pull request when you refresh.</p>
            <Show when={failed()}>{(text) => <p role="alert">{text()}</p>}</Show>
          </div>
        )}
      </Popover>
    </Show>
  );
}
