import { listenNativePaths, registerPathTarget } from "@/core/pathDrop";
import { formatDroppedPaths } from "@/features/terminal/lib/quoteShellPath";
import { createEffect, createSignal } from "solid-js";

export function blockFileNavigation(event: DragEvent) {
  if (event.dataTransfer?.types.includes("Files")) {
    event.preventDefault();
    event.stopPropagation();
  }
}

export function composerDrop(
  field: () => HTMLTextAreaElement,
  enabled: () => boolean,
  edit: (text: string) => void,
) {
  const [over, setOver] = createSignal(false);
  createEffect(enabled, (ready) => {
    const input = field();
    const surface = input.parentElement;
    if (!ready || !surface) return;
    const hit = (x: number, y: number) =>
      enabled() && input.isConnected && surface.contains(document.elementFromPoint(x, y));
    const target = {
      updateTarget(x: number, y: number) {
        const inside = hit(x, y);
        setOver(inside);
        return inside;
      },
      clearTarget: () => setOver(false),
      dropPath(paths: string[], x: number, y: number) {
        setOver(false);
        if (!paths.length || !hit(x, y)) return false;
        const left = input.value.slice(0, input.selectionStart);
        const right = input.value.slice(input.selectionEnd);
        const text = formatDroppedPaths(paths).trimEnd();
        const insert = (/\S$/.test(left) ? " " : "") + text + (/^\S/.test(right) ? " " : "");
        input.setRangeText(insert, input.selectionStart, input.selectionEnd, "end");
        edit(input.value);
        input.focus({ preventScroll: true });
        return true;
      },
    };
    const unregister = registerPathTarget(surface, target);
    const stop = listenNativePaths(target);
    return () => {
      unregister();
      stop?.();
      setOver(false);
    };
  });
  return over;
}
