import { createEffect, createUniqueId, omit, onSettled, untrack } from "solid-js";
import { useGroup } from "./resizable-context";
import type { PanelProps } from "./resizable-context";

export function ResizablePanel(props: PanelProps) {
  const rest = omit(
    props,
    "defaultSize",
    "minSize",
    "maxSize",
    "collapsible",
    "collapsedSize",
    "onResize",
    "panelRef",
    "class",
    "style",
    "elementRef",
  );
  const group = useGroup();
  const defaultId = createUniqueId();
  const id = () => props.id || defaultId;
  let element!: HTMLDivElement;
  onSettled(() => {
    const panel = {
      get id() {
        return untrack(id);
      },
      element,
      props,
    };
    const unregister = group.register(panel);
    props.panelRef?.(group.panelHandle(panel));
    return unregister;
  });
  createEffect(id, group.scheduleMeasure, { defer: true });

  return (
    <div
      {...rest}
      ref={(node) => {
        element = node;
        props.elementRef?.(node);
      }}
      id={id()}
      data-panel=""
      data-slot="resizable-panel"
      style={{
        display: "flex",
        "min-width": "0",
        "min-height": "0",
        "flex-basis":
          group.layout()[id()] === undefined && props.defaultSize !== undefined
            ? typeof props.defaultSize === "number"
              ? `${props.defaultSize}px`
              : props.defaultSize
            : "0",
        "flex-grow":
          group.layout()[id()] ?? (props.defaultSize === undefined ? 1 : 0),
        "flex-shrink": 1,
      }}
    >
      <div
        class={props.class}
        style={{
          "max-height": "100%",
          "max-width": "100%",
          "flex-grow": 1,
          overflow: "auto",
          ...props.style,
          "touch-action":
            group.orientation() === "horizontal" ? "pan-y" : "pan-x",
        }}
      >
        {props.children}
      </div>
    </div>
  );
}
