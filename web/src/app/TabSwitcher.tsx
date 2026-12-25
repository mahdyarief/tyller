import type { SpaceView_Serialize } from "@/core/commands";
import { createSignal, onSettled } from "solid-js";

export function createTabSwitcher(
  view: () => SpaceView_Serialize | undefined,
  focus: (id: number) => void,
) {
  type Selection = { order: number[]; index: number };
  const [state, setState] = createSignal<Selection | null>(null);
  const cancel = () => setState(null);
  function step(delta: 1 | -1) {
    setState((prev) => {
      const space = view();
      if (!space || space.activeTabId === null) return null;
      const candidates = new Set(space.tabs.map((tab) => tab.id));
      const order =
        prev?.order ??
        [
          ...new Set([space.activeTabId, ...space.tabMru, ...candidates]),
        ].filter((id) => candidates.has(id));
      return order.length < 2
        ? null
        : {
            order,
            index: ((prev?.index ?? 0) + delta + order.length) % order.length,
          };
    });
  }
  onSettled(() => {
    const release = (event: KeyboardEvent) => {
      const s = state();
      if (
        !s ||
        event.ctrlKey ||
        event.metaKey ||
        event.altKey ||
        event.shiftKey
      )
        return;
      cancel();
      const id = s.order[s.index];
      if (id !== s.order[0] && view()?.tabs.some((tab) => tab.id === id))
        focus(id);
    };
    const cancelOnEscape = (event: KeyboardEvent) => {
      if (state() && event.key === "Escape") {
        event.preventDefault();
        event.stopImmediatePropagation();
        cancel();
      }
    };
    window.addEventListener("keyup", release, true);
    window.addEventListener("keydown", cancelOnEscape, true);
    window.addEventListener("blur", cancel);
    return () => {
      window.removeEventListener("keyup", release, true);
      window.removeEventListener("keydown", cancelOnEscape, true);
      window.removeEventListener("blur", cancel);
    };
  });
  return { state, step, cancel };
}
