import { movesFocus } from "@/core/useNarrowViewport";
import { Toaster } from "@/ui/sonner";
import { onCleanup } from "solid-js";

export default function WindowOverlays() {
  const events = new AbortController();
  const options = { capture: true, signal: events.signal };
  let disposeHints: (() => void) | undefined;
  let pending: Event | undefined;
  let loading = false;
  // On touch, a page or panel that takes the focus itself shows no hint.
  let keyboard = movesFocus("");

  async function loadHints(event: Event) {
    if (event.type === "focusin" && !keyboard) return;
    if ("pointerType" in event && event.pointerType === "touch") {
      keyboard = false;
      return;
    }
    if (!(event.target instanceof Element && event.target.closest("[title]")))
      return;
    pending = event;
    if (loading) return;
    loading = true;
    const { installTitleHost } = await import("@/ui/title-host");
    if (events.signal.aborted) return;
    events.abort();
    disposeHints = installTitleHost(pending, keyboard);
    pending = undefined;
  }

  function cancel(event: Event) {
    keyboard = event instanceof KeyboardEvent && movesFocus(event.key);
    pending = undefined;
  }
  for (const type of ["pointerover", "focusin"])
    document.addEventListener(type, loadHints, options);
  for (const type of ["pointerdown", "keydown", "touchstart"])
    document.addEventListener(type, cancel, { ...options, passive: true });
  onCleanup(() => {
    events.abort();
    disposeHints?.();
  });
  return <Toaster position="bottom-right" />;
}
