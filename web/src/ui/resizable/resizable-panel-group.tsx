import { cn } from "@/core/utils";
import { createEffect, createSignal, omit, onSettled } from "solid-js";
import { EPSILON, type Limits, normalize, percentage, resizeDivider, transfer } from "./layout";
import { Group } from "./resizable-context";
import type { GroupProps, Layout, Panel, Size, Orientation, ResizablePanelHandle } from "./resizable-context";

export function ResizablePanelGroup(props: GroupProps) {
  const rest = omit(
    props,
    "orientation",
    "defaultLayout",
    "layout",
    "onLayoutChange",
    "onLayoutChanged",
    "elementRef",
  );
  const orientation = () => props.orientation ?? "horizontal";
  const [layout, setLayout] = createSignal<Layout>({});
  const [panels, setPanels] = createSignal<readonly Panel[]>([]);
  const registered = new Map<Element, Panel>();
  const recentLayouts = new Map<string, readonly number[]>();
  const previousSizes = new Map<string, Size>();
  const expanded = new Map<string, number>();
  let element!: HTMLDivElement;
  let pixels = 0;
  let initialMeasured = false;
  let measuredOrientation: Orientation;
  let topologyKey = "";
  let ordered: Panel[] = [];
  let orderedIds: string[] = [];
  let current: readonly number[] = [];
  let originalDrag: readonly number[] | undefined;
  let appliedLayout: Layout | undefined;
  let finishActiveDrag: (() => void) | undefined;
  const notifications: (() => void)[] = [];
  let notifying = false;
  let measureScheduled = false;

  function notify(batch: () => void) {
    notifications.push(batch);
    if (notifying) return;
    notifying = true;
    try {
      for (const publish of notifications) publish();
    } finally {
      notifications.length = 0;
      notifying = false;
    }
  }

  function limits(panel: Panel, basis = pixels): Limits {
    const min = Math.min(
      100,
      Math.max(0, percentage(panel.props.minSize ?? "0%", basis)),
    );
    return {
      min,
      max: Math.min(
        100,
        Math.max(min, percentage(panel.props.maxSize ?? "100%", basis)),
      ),
      collapsed: panel.props.collapsible
        ? Math.min(
            min,
            Math.max(0, percentage(panel.props.collapsedSize ?? 0, basis)),
          )
        : undefined,
    };
  }

  function snapshot() {
    return Object.fromEntries(
      orderedIds.map((id, index) => [id, current[index]]),
    );
  }

  function report(
    next: readonly number[],
    isUserInteraction: boolean,
    remeasure = false,
  ) {
    const changed =
      next.some(
        (size, index) => Math.abs(size - (current[index] ?? -1)) >= EPSILON,
      ) || next.length !== current.length;
    if (!changed && !remeasure) return;
    current = next;
    const values = snapshot();
    setLayout(values);
    const callbacks: (() => void)[] = [];
    for (const [index, panel] of ordered.entries()) {
      const onResize = panel.props.onResize;
      if (!onResize) continue;
      const size = {
        asPercentage: next[index],
        inPixels: (next[index] * pixels) / 100,
      };
      const previous = previousSizes.get(panel.id);
      if (
        previous?.asPercentage !== size.asPercentage ||
        previous.inPixels !== size.inPixels
      ) {
        previousSizes.set(panel.id, size);
        callbacks.push(() => onResize(size, panel.id, previous));
      }
    }
    const onChange = props.onLayoutChange;
    const onChanged = originalDrag ? undefined : props.onLayoutChanged;
    notify(() => {
      for (const callback of callbacks) callback();
      onChange?.(values);
      onChanged?.(values, { isUserInteraction });
    });
  }

  function defaults(declaredLayout: Layout | undefined) {
    const declared = ordered.map(
      ({ id, props: panel }) =>
        declaredLayout?.[id] ??
        props.defaultLayout?.[id] ??
        (panel.defaultSize === undefined
          ? undefined
          : percentage(panel.defaultSize, pixels)),
    );
    const sum = declared.reduce<number>(
      (total, value) => total + (value ?? 0),
      0,
    );
    const unspecified = declared.filter((size) => size === undefined).length;
    return declared.map((size) => size ?? (100 - sum) / unspecified);
  }

  function measure(
    declaredLayout: Layout | undefined,
    nextOrientation: Orientation,
  ) {
    const vertical = nextOrientation === "vertical";
    const axis = vertical ? "offsetHeight" : "offsetWidth";
    const groupSize = vertical ? element.clientHeight : element.clientWidth;
    const available =
      groupSize -
      Array.from(element.children).reduce(
        (total, child) =>
          total +
          (child.hasAttribute("data-separator")
            ? (child as HTMLElement)[axis]
            : 0),
        0,
      );
    if (available <= 0) return;

    const next = Array.from(element.children).flatMap((child) => {
      const panel = registered.get(child);
      return panel ? [panel] : [];
    });
    const topologyChanged =
      next.length !== ordered.length ||
      next.some(
        (panel, index) =>
          panel !== ordered[index] || panel.id !== orderedIds[index],
      );
    const layoutChanged = declaredLayout !== appliedLayout;
    if (
      !topologyChanged &&
      !layoutChanged &&
      available === pixels &&
      nextOrientation === measuredOrientation
    )
      return;
    finishActiveDrag?.();
    appliedLayout = declaredLayout;
    if (topologyChanged) {
      if (ordered.length) {
        recentLayouts.delete(topologyKey);
        recentLayouts.set(topologyKey, current);
        if (recentLayouts.size > 4) {
          const oldest = recentLayouts.keys().next().value;
          if (oldest !== undefined) recentLayouts.delete(oldest);
        }
      }
      orderedIds = next.map((panel) => panel.id);
      for (const id of expanded.keys())
        if (!orderedIds.includes(id)) expanded.delete(id);
      for (const id of previousSizes.keys())
        if (!orderedIds.includes(id)) previousSizes.delete(id);
      ordered = next;
      topologyKey = JSON.stringify(orderedIds);
      setPanels(next);
    }
    const previousLimits = ordered.map((panel) => limits(panel, available));
    measuredOrientation = nextOrientation;
    const isInitial =
      (layoutChanged && !!declaredLayout) ||
      (!initialMeasured && topologyChanged);
    const isTopology = topologyChanged && !isInitial;
    pixels = available;
    let sourceMeasured: readonly number[];
    if (isInitial) {
      // Size against usable space. The common normalization below handles
      // mixed pixel and percentage defaults without counting dividers twice.
      sourceMeasured = defaults(declaredLayout);
    } else if (isTopology) {
      pixels = groupSize;
      sourceMeasured = recentLayouts.get(topologyKey) ?? defaults(declaredLayout);
      sourceMeasured = normalize(
        sourceMeasured,
        ordered.map((panel) => limits(panel, groupSize)),
      );
      pixels = available;
      sourceMeasured = sourceMeasured.map((size, index) =>
        size === limits(ordered[index], groupSize).collapsed
          ? (limits(ordered[index], available).collapsed ?? size)
          : size,
      );
    } else {
      sourceMeasured = current.map((size, index) =>
        size === previousLimits[index].collapsed
          ? (limits(ordered[index], available).collapsed ?? size)
          : size,
      );
    }
    report(
      normalize(sourceMeasured, ordered.map((panel) => limits(panel, available))),
      false,
      true,
    );
    initialMeasured = true;
  }

  createEffect(
    () => [props.layout, orientation()] as const,
    ([declaredLayout, direction]) => {
      if (element?.isConnected) measure(declaredLayout, direction);
    },
    { defer: true },
  );

  const measureFromDom = () => measure(props.layout, orientation());
  function scheduleMeasure() {
    if (measureScheduled) return;
    measureScheduled = true;
    queueMicrotask(() => {
      measureScheduled = false;
      if (element.isConnected) measureFromDom();
    });
  }

  function panelHandle(panel: Panel): ResizablePanelHandle {
    const getSize = () => {
      const asPercentage = current[ordered.indexOf(panel)] ?? 0;
      return { asPercentage, inPixels: (asPercentage * pixels) / 100 };
    };
    const isCollapsed = () =>
      getSize().asPercentage === limits(panel).collapsed;
    function resizeTo(target: number, isUserInteraction: boolean) {
      const index = ordered.indexOf(panel);
      if (index < 0) return;
      const other = ordered
        .map((_, otherIndex) => otherIndex)
        .filter((otherIndex) => otherIndex !== index)
        .sort((a, b) => Math.abs(a - index) - Math.abs(b - index));
      const start = current[index];
      const next = transfer(
        current,
        ordered.map((panel) => limits(panel)),
        [index],
        other,
        target - start,
      );
      if (limits(panel).collapsed === next[index] && start !== next[index]) {
        expanded.set(panel.id, start);
      }
      report(next, isUserInteraction);
    }
    return {
      getSize,
      isCollapsed,
      resize: (size) => resizeTo(percentage(size, pixels), false),
      collapse: () => {
        const collapsed = limits(panel).collapsed;
        if (collapsed !== undefined) resizeTo(collapsed, false);
      },
      expand: () => {
        if (isCollapsed())
          resizeTo(expanded.get(panel.id) ?? limits(panel).min, false);
      },
    };
  }

  const controller = {
    orientation,
    panels,
    layout,
    limits,
    scheduleMeasure,
    panelHandle,
    register(panel: Panel) {
      registered.set(panel.element, panel);
      return () => {
        registered.delete(panel.element);
      };
    },
    split(handle: HTMLDivElement) {
      let previous = handle?.previousElementSibling;
      while (previous) {
        const panel = registered.get(previous);
        if (panel) return panels().indexOf(panel) + 1;
        previous = previous.previousElementSibling;
      }
      return 0;
    },
    dividerDelta(split: number, delta: number, original?: readonly number[]) {
      if (split <= 0 || split >= ordered.length || original !== originalDrag)
        return;
      const constraints = ordered.map((panel) => limits(panel));
      const next = resizeDivider(
        original ?? current,
        constraints,
        split,
        delta,
        original === undefined,
      );
      for (let index = 0; index < next.length; index++) {
        const collapsed = constraints[index].collapsed;
        if (next[index] === collapsed && current[index] !== collapsed) {
          expanded.set(ordered[index].id, (original ?? current)[index]);
        }
      }
      report(next, true);
    },
    resetDivider(split: number) {
      if (originalDrag || split <= 0 || split >= ordered.length) return;
      const panel = ordered
        .slice(split - 1, split + 1)
        .find(({ props }) => props.defaultSize !== undefined);
      if (panel?.props.defaultSize !== undefined)
        panelHandle(panel).resize(panel.props.defaultSize);
    },
    toggleDivider(split: number) {
      const panel = ordered[split - 1];
      if (!panel?.props.collapsible || originalDrag) return;
      const { min, collapsed } = limits(panel);
      if (collapsed === undefined) return;
      const size = current[split - 1];
      const target =
        size === collapsed ? (expanded.get(panel.id) ?? min) : collapsed;
      controller.dividerDelta(split, target - size);
    },
    startDrag(finish: () => void) {
      if (originalDrag) return undefined;
      originalDrag = current;
      finishActiveDrag = finish;
      return current;
    },
    finishDrag(original: readonly number[]) {
      if (original !== originalDrag) return;
      originalDrag = undefined;
      finishActiveDrag = undefined;
      if (
        original.some(
          (value, index) => Math.abs(value - current[index]) >= EPSILON,
        )
      ) {
        const values = snapshot();
        const onChanged = props.onLayoutChanged;
        notify(() => onChanged?.(values, { isUserInteraction: true }));
      }
    },
    pointerScale() {
      const vertical = orientation() === "vertical";
      const rect = element.getBoundingClientRect();
      const visualLength = vertical ? rect.height : rect.width;
      const logicalLength = vertical
        ? element.offsetHeight
        : element.offsetWidth;
      const scale =
        visualLength > 0 && logicalLength > 0
          ? logicalLength / visualLength
          : 1;
      return pixels > 0 ? (scale * 100) / pixels : 0;
    },
  };

  onSettled(() => {
    // Child panels register in their own settled callbacks.
    scheduleMeasure();
    const resize = new ResizeObserver(measureFromDom);
    resize.observe(element);
    const children = new MutationObserver(measureFromDom);
    children.observe(element, { childList: true });
    return () => {
      resize.disconnect();
      children.disconnect();
    };
  });

  return (
    <Group value={controller}>
      {/* biome-ignore lint/a11y/useAriaPropsSupportedByRole: The legacy group styling uses this orientation attribute. */}
      <div
        {...rest}
        ref={(node) => {
          element = node;
          props.elementRef?.(node);
        }}
        data-slot="resizable-panel-group"
        data-group=""
        aria-orientation={orientation()}
        class={cn(
          "flex h-full w-full aria-[orientation=vertical]:flex-col",
          props.class,
        )}
        style={{
          display: "flex",
          "flex-direction": orientation() === "vertical" ? "column" : "row",
          "flex-wrap": "nowrap",
          overflow: "hidden",
          ...props.style,
        }}
      >
        {props.children}
      </div>
    </Group>
  );
}
