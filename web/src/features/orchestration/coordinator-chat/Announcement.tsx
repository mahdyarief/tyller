import { createMemo, Show } from "solid-js";
import type { ChatSnapshot_Serialize as Snapshot } from "@/core/bindings";

const messages = {
  completed: "Coordinator reply complete.",
  failed: "Coordinator reply failed.",
  uncertain: "Coordinator reply interrupted.",
  awaitingApproval: "Coordinator needs your approval.",
};

function outcome(state: Snapshot["state"]) {
  if (state === "completed" || state === "failed" || state === "awaitingApproval" || state === "uncertain")
    return messages[state];
}

// Only live journal transitions count. A page can contain several transitions
// when notifications coalesce, including a new turn after the last reply.
export function Announcement(props: { snapshot?: Snapshot }) {
  let previous: Snapshot | undefined;
  const event = createMemo(() => {
    const current = props.snapshot;
    const prior = previous;
    previous = current;
    if (!prior || !current || current.change.generation !== prior.change.generation) return;
    const texts: string[] = [];
    for (const { seq, item } of current.page.records) {
      if (seq <= prior.change.revision || item.kind !== "turn") continue;
      const text = outcome(item.state);
      if (text) texts.push(text);
    }
    const fallback = outcome(current.state);
    if (!texts.length && fallback && prior.state !== current.state) texts.push(fallback);
    return texts.length ? { text: texts.join(" ") } : undefined;
  });
  return <div aria-live="polite" aria-atomic="true" class="sr-only">
    <Show keyed when={event()}>{value => <span>{value.text}</span>}</Show>
  </div>;
}
