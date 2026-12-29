import type { ChatAction, ChatReply_Serialize, PullStatus, ReminderStatus } from "@/core/bindings";
import { checksName, stateName } from "@/features/github/lib/words";
import { Button } from "@/ui/button";
import { Popover } from "@/ui/popover";
import { createMemo, createSignal, For, Show } from "solid-js";
import { reminderTime } from "./coordinator-chat/Reminders";
import { readLink } from "./taskLinks";

type Item = { id: number; revision: number; status: string; links?: string[] };
type Row = { task: Item; link: string; number: number };

const isOpen = (seen: PullStatus) => seen.state === "open" || seen.state === "draft";

/** The newest pull request of every open task, and of a closed one while it was last seen open. */
export const pullRows = (tasks: readonly Item[], seen: readonly PullStatus[]): Row[] =>
  tasks.flatMap((task) => {
    const closed = task.status === "done" || task.status === "canceled";
    if (closed && !seen.some((item) => item.task === task.id && isOpen(item))) return [];
    const link = task.links?.filter((text) => readLink(text).kind === "pull").at(-1);
    const number = link && readLink(link).number;
    return link && number ? [{ task, link, number }] : [];
  });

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
    const seen = props.seen.find((item) => item.task === row.task.id && item.link === row.link);
    if (!seen) return "Not read yet";
    const checks = seen.checks ? `, checks: ${checksName[seen.checks].toLowerCase()}` : "";
    return `${stateName[seen.state]}${checks} at ${seen.head.slice(0, 7)}, read ${reminderTime(seen.at)}`;
  };
  const reminded = (row: Row) => props.reminders.some((item) => item.task === row.task.id && !item.told);
  return (
    <Show when={rows().length}>
      <div class="mx-auto w-full max-w-3xl shrink-0">
        <Popover side="top" label="Pull requests" class="w-80 max-w-[calc(100vw-2rem)] p-2 text-xs"
          trigger={({ id, open, toggle }) => (
            <Button variant="outline" aria-haspopup="dialog" aria-expanded={open() ? "true" : "false"}
              aria-controls={open() ? id : undefined} class="bg-card px-3 shadow-sm pointer-coarse:h-11" onClick={toggle}>
              {rows().length === 1 ? "1 pull request" : `${rows().length} pull requests`}
            </Button>
          )}>
          {() => (
            <div class="flex flex-col gap-2">
              <For each={rows()} keyed={(row) => row.task.id}>
                {(row) => (
                  <div class="flex min-w-0 flex-col gap-1">
                    <p class="[overflow-wrap:anywhere]">
                      Task #{row().task.id} · #{row().number} <span class="text-koma-dim">{about(row())}</span>
                    </p>
                    <Show when={props.canAct}>
                      <div class="flex flex-wrap gap-1">
                        <Button size="sm" variant="outline" disabled={busy()} aria-label={`Refresh pull request #${row().number}`}
                          onClick={() => void act({ kind: "readPull", task: row().task.id, link: row().link },
                            "GitHub could not be read. Try again.")}>
                          Refresh
                        </Button>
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
      </div>
    </Show>
  );
}
