import { Show } from "solid-js";
import type { ChatItem_Serialize } from "@/core/bindings";
import { Button } from "@/ui/button";
import type { WorkerSession } from "../WorkerPanel";

// Resolve links against the active panel. A journal record never supplies a
// tab number or a path, and stale records cannot open a different Space.
export const taskLinks = new WeakMap<WorkerSession, (id: number) => void>();

export function EventLinks(props: {
  item: ChatItem_Serialize;
  session?: WorkerSession;
}) {
  const event = () => props.item.kind === "worker" ? props.item : undefined;
  const task = () => props.session?.catalog()?.tasks?.find(
    (row) => String(row.id) === event()?.task,
  );
  const tab = () => props.session?.runs().find(
    (run) => run.runId === event()?.run,
  )?.tabId;
  return (
    <Show when={event() && props.session} keyed>
      {(session) => (
        <div class="flex flex-wrap gap-1">
          <Show when={task()} keyed>
            {(row) => (
              <Button size="sm" variant="ghost"
                onClick={() => taskLinks.get(session)?.(row.id)}>
                Open task #{row.id}
              </Button>
            )}
          </Show>
          <Show when={tab()} keyed>
            {(id) => (
              <Button size="sm" variant="ghost" onClick={() => session.focus(id)}>
                Open worker terminal
              </Button>
            )}
          </Show>
        </div>
      )}
    </Show>
  );
}
