import { isTauri } from "@tauri-apps/api/core";
import { nativeDropClientPoint } from "./nativeDropPoint";
import { IS_WINDOWS } from "./platform";
import { listenWindowFileDrop } from "./windowFileDrop";

export type PathDropTarget = {
  updateTarget(x: number, y: number): boolean;
  dropPath(paths: string[], x: number, y: number): boolean;
  clearTarget(): void;
};

// Explorer drags use pointer events, so route to the surface under the
// pointer even when a child (the editor or a button) is the hit target.
const surfaces = new WeakMap<Element, PathDropTarget>();

export function pathTargetAt(element: Element | null) {
  while (element && !surfaces.has(element)) element = element.parentElement;
  return element ? surfaces.get(element) : undefined;
}

export function registerPathTarget(element: Element, target: PathDropTarget) {
  surfaces.set(element, target);
  return () => surfaces.delete(element);
}

export function listenNativePaths(target: PathDropTarget) {
  if (!isTauri()) return;
  return listenWindowFileDrop((payload) => {
    if (payload.type === "leave") return target.clearTarget();
    const { x, y } = nativeDropClientPoint(payload.position, IS_WINDOWS, window.devicePixelRatio);
    if (payload.type === "drop") target.dropPath(payload.paths, x, y);
    else target.updateTarget(x, y);
  }, (error) => console.error("Could not listen for file drops", error));
}
