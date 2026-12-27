import { For, Show } from "solid-js";
import type { WorkerSession } from "../WorkerPanel";
import { historyLabel } from "./Engine";
import { EventLinks } from "./Events";
import { type rows, turnStatus } from "./history";
import { directTitle } from "./Policy";
import { wakeLabel } from "./Wake";

export function HistoryRow(props: {
  row: ReturnType<typeof rows>[number];
  session?: WorkerSession;
}) {
  const record = () => props.row.record;
  const status = () => {
    const item = record().item;
    if (item.kind === "turn") return turnStatus[item.state];
    if (item.kind === "effectEnded") return item.success ? "Done" : "Failed";
    return "Working";
  };
  return (
    <article class="border-b border-koma-border py-2 [overflow-wrap:anywhere]">
      <Show when={props.row.events} fallback={
        <>
          <strong class="text-koma-dim">
            {wakeLabel(record()) ?? directTitle(record().item) ?? historyLabel(record())[0]}
          </strong>
          <p class="whitespace-pre-wrap">{historyLabel(record())[1]}</p>
          <EventLinks item={record().item} session={props.session} />
        </>
      }>
        {(events) => (
          <details>
            <summary class="cursor-pointer">
              <strong>{status()}</strong>
              <Show when={record().item.kind === "turn" && historyLabel(record())[1]}>
                {(reason) => <span> · {reason()}</span>}
              </Show>
            </summary>
            <For each={events()} keyed={event => event.seq}>
              {(event) => <p class="text-koma-dim">{historyLabel(event()).filter(Boolean).join(" · ")}</p>}
            </For>
          </details>
        )}
      </Show>
    </article>
  );
}
