import { createEffect, createSignal } from "solid-js";
import { errorText } from "./approveGroup";

/** One saved choice. It shows the new value at once and goes back when saving fails. */
export function createSettingChoice<T extends string>(props: {
  saved: () => T | undefined;
  fallback: T;
  canChange: () => boolean | undefined;
  save: (next: T) => Promise<void>;
}) {
  const [pending, setPending] = createSignal(false);
  const [error, setError] = createSignal("");
  const [optimistic, setOptimistic] = createSignal<T | undefined>();
  const value = () => optimistic() ?? props.saved() ?? props.fallback;
  createEffect(
    () => props.saved(),
    () => {
      setOptimistic(undefined);
    },
  );
  const disabled = () => pending() || props.canChange() !== true;
  function change(next: T) {
    if (disabled() || next === value()) return;
    setError("");
    setOptimistic(() => next);
    setPending(true);
    void (async () => {
      try {
        await props.save(next);
      } catch (e) {
        setOptimistic(undefined);
        setError(errorText(e));
      } finally {
        setPending(false);
      }
    })();
  }
  return { value, disabled, change, error };
}
