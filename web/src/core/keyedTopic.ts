import {
  createEffect,
  createRoot,
  createSignal,
  getOwner,
  runWithOwner,
  type Accessor,
} from "solid-js";

/**
 * Subscribe to a topic keyed by `read()`. The previous root is disposed on
 * key change (or unmount) before the next one subscribes, so stale topics
 * release cleanly under Solid 2's effect-owner rules.
 */
export function keyedTopic<T>(
  read: () => string | null | undefined,
  make: (key: string) => T,
): Accessor<T | undefined> {
  const [value, setValue] = createSignal<T>();
  const host = getOwner();
  createEffect(read, (key) => {
    if (!key) {
      setValue(undefined);
      return;
    }
    let next: T | undefined;
    const dispose = runWithOwner(host, () =>
      createRoot((d) => {
        next = make(key);
        return d;
      }),
    );
    setValue(() => next);
    return dispose;
  });
  return value;
}
