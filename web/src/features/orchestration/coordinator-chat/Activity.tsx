import type { ChatChanged, ChatSnapshot_Serialize } from "@/core/bindings";
import { createEffect, createSignal, Show } from "solid-js";

// Heartbeats do not append to the journal or change the revision.
export function latestActivity(
  snapshot: ChatSnapshot_Serialize | undefined | null,
  hint?: ChatChanged | null,
) {
  if (!snapshot) return;
  const saved = snapshot.change;
  if (snapshot.chats && !snapshot.activeTurn) return saved;
  return hint?.activationEpoch === saved.activationEpoch &&
    (!hint.turn || hint.turn === snapshot.activeTurn) &&
    hint.generation === saved.generation &&
    hint.revision === saved.revision &&
    (hint.activityAt ?? 0) >= (saved.activityAt ?? 0)
    ? hint
    : saved;
}

export function QueueHint(props: {
  busy: boolean;
  last?: number | null;
  queue: boolean;
}) {
  const [silent, setSilent] = createSignal(false);
  createEffect(
    () => props.last,
    (last) => {
      setSilent(false);
      if (!last) return;
      const remaining = Math.min(60000, last + 60000 - Date.now());
      if (remaining <= 0) return void setSilent(true);
      const timer = setTimeout(() => setSilent(true), remaining);
      return () => clearTimeout(timer);
    },
  );
  return (
    <Show
      when={silent() && !props.busy}
      fallback={
        <Show when={props.queue}>
          <span class="text-koma-dim max-sm:sr-only">
            {props.busy ? "Confirming…" : "Type to queue"}
          </span>
        </Show>
      }
    >
      <span class="text-koma-dim max-sm:w-16 max-sm:text-center max-sm:text-[11px]">
        No response for 60s
      </span>
    </Show>
  );
}

// Passive receipts and pending worker requests may update without a journal row.
export function watchChat(
  epoch: number,
  change: () => ChatChanged | undefined,
  snapshot: () => ChatSnapshot_Serialize | undefined,
  refresh: () => void,
) {
  createEffect(
    () =>
      [
        change()?.activationEpoch,
        change()?.revision,
        change()?.generation,
        change()?.asks,
      ] as const,
    ([activation, revision, generation, asks], old) => {
      if (activation !== epoch) return;
      const current = snapshot()?.change;
      if (
        revision !== current?.revision ||
        generation !== current?.generation ||
        (asks != null && asks !== old?.[3])
      )
        refresh();
    },
  );
}
