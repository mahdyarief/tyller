import { createEffect, createSignal } from "solid-js";

/** A shorter wait shows nothing: a text that only flashes looks like a fault. */
const SLOW_MS = 500;

/** True once `waiting` has lasted `SLOW_MS`. */
export function createSlow(waiting: () => boolean) {
  const [slow, setSlow] = createSignal(false);
  createEffect(waiting, (value) => {
    if (!value) return;
    const timer = setTimeout(() => setSlow(true), SLOW_MS);
    return () => {
      clearTimeout(timer);
      setSlow(false);
    };
  });
  return slow;
}

/** A terminal still to come: said only when it takes long. */
export function Connecting(props: { onMount?: () => void }) {
  const slow = createSlow(() => true);
  return (
    <p
      ref={() => props.onMount?.()}
      role="status"
      class="p-4 text-sm text-muted-foreground"
    >
      {slow() && "Connecting..."}
    </p>
  );
}
