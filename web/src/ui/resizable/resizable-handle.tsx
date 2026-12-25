import { cn } from "@/core/utils";
import { createMemo, createSignal, omit, onCleanup, onSettled } from "solid-js";
import { resizeDivider } from "./layout";
import { useGroup } from "./resizable-context";
import type { HandleProps } from "./resizable-context";

export function ResizableHandle(props: HandleProps) {
  const rest = omit(
    props,
    "withHandle",
    "disabled",
    "disableDoubleClick",
    "onDragging",
    "elementRef",
  );
  const group = useGroup();
  let handle!: HTMLDivElement;
  let finish: (() => void) | undefined;
  const [dragging, setDragging] = createSignal(false);
  const [hovered, setHovered] = createSignal(false);
  const [focused, setFocused] = createSignal(false);
  const verticalGroup = () => group.orientation() === "vertical";
  const separator = createMemo(() => {
    const panels = group.panels();
    const split = group.split(handle);
    if (split <= 0 || split >= panels.length) return;
    const sizes = group.layout();
    const panel = panels[split - 1];
    const size = sizes[panel.id];
    const limits = panels.map(group.limits);
    const { min, max, collapsed } = limits[split - 1];
    const current = panels.map(({ id }) => sizes[id]);
    return {
      id: panel.id,
      size,
      min: resizeDivider(current, limits, split, (collapsed ?? min) - size)[
        split - 1
      ],
      max: resizeDivider(current, limits, split, max - size)[split - 1],
    };
  });

  function start(event: PointerEvent) {
    if (
      event.defaultPrevented ||
      props.disabled ||
      event.button !== 0 ||
      finish
    )
      return;
    const split = group.split(handle);
    if (split <= 0 || split >= group.panels().length) return;
    const origin = verticalGroup() ? event.clientY : event.clientX;
    const id = event.pointerId;
    const view = handle.ownerDocument.defaultView;
    if (!view) return;
    const abort = () => finish?.();
    const original = group.startDrag(abort);
    if (!original) return;
    const scale = group.pointerScale();
    const move = (next: PointerEvent) => {
      if (next.pointerId !== id) return;
      const distance = (verticalGroup() ? next.clientY : next.clientX) - origin;
      group.dividerDelta(split, distance * scale, original);
    };
    const end = (next: PointerEvent) => {
      if (next.pointerId === id) finish?.();
    };
    const cursor = handle.ownerDocument.body.style.cursor;
    handle.ownerDocument.body.style.cursor = verticalGroup()
      ? "ns-resize"
      : "ew-resize";
    finish = () => {
      view.removeEventListener("pointermove", move, true);
      view.removeEventListener("pointerup", end, true);
      view.removeEventListener("pointercancel", end, true);
      view.removeEventListener("blur", abort);
      handle.ownerDocument.body.style.cursor = cursor;
      finish = undefined;
      setDragging(false);
      group.finishDrag(original);
      props.onDragging?.(false);
    };
    view.addEventListener("pointermove", move, true);
    view.addEventListener("pointerup", end, true);
    view.addEventListener("pointercancel", end, true);
    view.addEventListener("blur", abort);
    event.preventDefault();
    handle.focus({ preventScroll: true });
    setDragging(true);
    props.onDragging?.(true);
  }

  function keyDown(event: KeyboardEvent) {
    if (event.defaultPrevented || props.disabled) return;
    const split = group.split(handle);
    if (event.key === "Enter") {
      group.toggleDivider(split);
    } else if (event.key === "F6") {
      const siblings = Array.from(handle.parentElement?.children ?? []).filter(
        (element): element is HTMLElement =>
          element instanceof HTMLElement &&
          element.hasAttribute("data-separator") &&
          element.tabIndex >= 0,
      );
      const next = siblings.indexOf(handle) + (event.shiftKey ? -1 : 1);
      siblings[(next + siblings.length) % siblings.length]?.focus({
        preventScroll: true,
      });
    } else {
      const forward = verticalGroup() ? "ArrowDown" : "ArrowRight";
      const backward = verticalGroup() ? "ArrowUp" : "ArrowLeft";
      const delta = { Home: -100, End: 100, [forward]: 5, [backward]: -5 }[
        event.key
      ];
      if (delta === undefined) return;
      group.dividerDelta(split, delta);
    }
    event.preventDefault();
  }

  onSettled(() => {
    const listeners = new AbortController();
    const options = { signal: listeners.signal };
    handle.addEventListener("pointerdown", start, options);
    handle.addEventListener("keydown", keyDown, options);
    handle.addEventListener("pointerenter", () => setHovered(true), options);
    handle.addEventListener("pointerleave", () => setHovered(false), options);
    handle.addEventListener("focus", () => setFocused(true), options);
    handle.addEventListener("blur", () => setFocused(false), options);
    handle.addEventListener(
      "dblclick",
      (event) => {
        if (
          !event.defaultPrevented &&
          !props.disabled &&
          !props.disableDoubleClick
        ) {
          group.resetDivider(group.split(handle));
        }
      },
      options,
    );
    return () => listeners.abort();
  });
  onCleanup(() => finish?.());

  return (
    // biome-ignore lint/a11y/useSemanticElements: The interactive separator can contain a grip.
    <div
      {...rest}
      ref={(node) => {
        handle = node;
        props.elementRef?.(node);
      }}
      data-slot="resizable-handle"
      data-separator={
        props.disabled
          ? "disabled"
          : dragging()
            ? "active"
            : focused()
              ? "focus"
              : hovered()
                ? "hover"
                : "inactive"
      }
      role="separator"
      tabindex={props.disabled ? undefined : 0}
      aria-disabled={props.disabled ? "true" : undefined}
      aria-orientation={verticalGroup() ? "horizontal" : "vertical"}
      aria-controls={separator()?.id}
      aria-valuemin={separator()?.min}
      aria-valuemax={separator()?.max}
      aria-valuenow={separator()?.size}
      class={cn(
        "relative z-20 flex w-px select-none items-center justify-center bg-border ring-offset-background after:absolute after:inset-y-0 after:left-1/2 after:w-3 after:-translate-x-1/2 data-[separator=active]:bg-ring/70 data-[separator=hover]:bg-ring/40 focus-visible:ring-1 focus-visible:ring-ring focus-visible:outline-hidden aria-[orientation=horizontal]:h-px aria-[orientation=horizontal]:w-full aria-[orientation=horizontal]:after:left-0 aria-[orientation=horizontal]:after:h-3 aria-[orientation=horizontal]:after:w-full aria-[orientation=horizontal]:after:translate-x-0 aria-[orientation=horizontal]:after:-translate-y-1/2 [&[aria-orientation=horizontal]>div]:rotate-90",
        verticalGroup()
          ? "after:min-h-[12px] pointer-coarse:after:min-h-[24px]"
          : "after:min-w-[12px] pointer-coarse:after:min-w-[24px]",
        props.class,
      )}
      style={{
        "flex-basis": "auto",
        cursor: props.disabled
          ? "not-allowed"
          : verticalGroup()
            ? "ns-resize"
            : "ew-resize",
        ...props.style,
        "flex-grow": 0,
        "flex-shrink": 0,
        "touch-action": "none",
      }}
    >
      {props.withHandle && (
        <div class="z-10 flex h-6 w-1 shrink-0 rounded-lg bg-border" />
      )}
    </div>
  );
}
