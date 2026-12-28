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
  images: (files: string[]) => void,
) {
  const [over, setOver] = createSignal<false | "path" | "image">(false);
  createEffect(enabled, (ready) => {
    const input = field();
    const surface = input.parentElement?.parentElement;
    if (!ready || !surface) return;
    const hit = (x: number, y: number) =>
      enabled() &&
      input.isConnected &&
      surface.contains(document.elementFromPoint(x, y));
    const target = {
      updateTarget(x: number, y: number) {
        const inside = hit(x, y);
        setOver(inside && "path");
        return inside;
      },
      clearTarget: () => setOver(false),
      dropPath(paths: string[], x: number, y: number) {
        setOver(false);
        if (!paths.length || !hit(x, y)) return false;
        const left = input.value.slice(0, input.selectionStart);
        const right = input.value.slice(input.selectionEnd);
        const text = formatDroppedPaths(paths).trimEnd();
        const insert =
          (/\S$/.test(left) ? " " : "") + text + (/^\S/.test(right) ? " " : "");
        input.setRangeText(
          insert,
          input.selectionStart,
          input.selectionEnd,
          "end",
        );
        edit(input.value);
        input.focus({ preventScroll: true });
        return true;
      },
    };
    const unregister = registerPathTarget(surface, target);
    const onPicker = (x: number, y: number) =>
      hit(x, y) &&
      !!document.elementFromPoint(x, y)?.closest("[data-image-picker]");
    const stop = listenNativePaths({
      ...target,
      updateTarget(x, y) {
        if (!onPicker(x, y)) return target.updateTarget(x, y);
        setOver("image");
        return true;
      },
      dropPath(paths, x, y) {
        if (!onPicker(x, y)) return target.dropPath(paths, x, y);
        setOver(false);
        const files = paths.filter((path) => /\.(png|jpe?g|webp)$/i.test(path));
        const rest = paths.filter((path) => !files.includes(path));
        if (files.length) images(files);
        if (rest.length) target.dropPath(rest, x, y);
        return true;
      },
    });
    return () => {
      unregister();
      stop?.();
      setOver(false);
    };
  });
  return over;
}
