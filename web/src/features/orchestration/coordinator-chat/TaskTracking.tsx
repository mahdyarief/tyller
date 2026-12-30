import type { ChatAccess_Serialize } from "@/core/bindings";
import { Button } from "@/ui/button";
import { Show } from "solid-js";
import type { WorkerSession } from "../WorkerPanel";
import { sessionKey } from "../workerSessionModel";
import type { HistoryEntry } from "./history";
import { replyOf } from "./replyQuote";

/** The title the host gives the task of a request: its first line after a quote. */
export function trackedTitle(request: string) {
  const line = [...(replyOf(request)?.rest ?? request).trim().split("\n")[0].replace(/[\s\p{C}]+/gu, " ").trim()];
  return line.length > 80 ? `${line.slice(0, 79).join("")}…` : line.join("");
}

const refusals: Record<string, string> = {
  queue_full: "Not tracked. The task list is full, close some tasks first.",
  not_granted: "Not tracked. This device may not add tasks in this Space.",
};

/** Names the task the host made for a request, or says why there is none. */
export function TrackedRequest(props: { row: HistoryEntry; session?: WorkerSession }) {
  // While switching Spaces the session can still hold the previous catalog.
  const current = () => {
    const session = props.session;
    if (session && session.key === sessionKey(session.props)) return session;
  };
  const id = () =>
    props.row.tracked?.auto === true ? props.row.tracked.task : undefined;
  const task = () =>
    current()
      ?.catalog()
      ?.tasks?.find((task) => task.id === id());
  const label = () =>
    `#${id()} ${task()?.title ?? trackedTitle(props.row.user ?? "")}`.trim();
  const open = () => task() && current()?.props.openChatTask;
  const refusal = () => {
    const code = props.row.tracked?.untracked;
    return code && (refusals[code] ?? "Not tracked. The task list could not be saved.");
  };
  return (
    <Show when={id()} fallback={<Show when={refusal()}>{(text) => <p class="text-koma-dim">{text()}</p>}</Show>}>
      {(task) => (
        <div aria-label="Tracked task" role="group" class="flex min-w-0 items-center gap-1 text-koma-dim">
          <span class="shrink-0">Tracked as</span>
          <Show
            when={open()}
            fallback={<span class="truncate">{label()}</span>}
          >
            <Button
              size="sm"
              variant="ghost"
              class="min-w-0 shrink max-sm:min-h-11"
              title={label()}
              onClick={() => open()?.(task())}
            >
              <span class="truncate">{label()}</span>
            </Button>
          </Show>
        </div>
      )}
    </Show>
  );
}

/** Says when the Coordinator cannot record tasks. */
export function TaskTracking(props: { access: ChatAccess_Serialize; setup?: () => void }) {
  return (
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
  );
}
