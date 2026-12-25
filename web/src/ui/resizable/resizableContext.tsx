import type { JSX } from "@solidjs/web";
import { createContext, useContext } from "solid-js";
import { type Limits, type PanelLength } from "./layout";

export type Orientation = "horizontal" | "vertical";

export type Layout = Record<string, number>;

export type Size = { asPercentage: number; inPixels: number };

type DivProps = Omit<JSX.HTMLAttributes<HTMLDivElement>, "ref" | "style"> & {
  style?: JSX.CSSProperties;
  elementRef?: (element: HTMLDivElement) => void;
};

export type GroupProps = DivProps & {
  orientation?: Orientation;
  defaultLayout?: Layout;
  layout?: Layout;
  onLayoutChange?: (layout: Layout) => void;
  onLayoutChanged?: (
    layout: Layout,
    meta: { isUserInteraction: boolean },
  ) => void;
};

export type ResizablePanelHandle = {
  collapse(): void;
  expand(): void;
  getSize(): Size;
  isCollapsed(): boolean;
  resize(size: PanelLength): void;
};

export type PanelProps = Omit<DivProps, "onResize"> & {
  defaultSize?: PanelLength;
  minSize?: PanelLength;
  maxSize?: PanelLength;
  collapsible?: boolean;
  collapsedSize?: PanelLength;
  onResize?: (size: Size, id: string, previous?: Size) => void;
  panelRef?: (handle: ResizablePanelHandle) => void;
};

export type HandleProps = DivProps & {
  withHandle?: boolean;
  disabled?: boolean;
  disableDoubleClick?: boolean;
  onDragging?: (active: boolean) => void;
};

export type Panel = { id: string; element: HTMLDivElement; props: PanelProps };

export const Group = createContext<{
  orientation: () => Orientation;
  layout: () => Layout;
  panels: () => readonly Panel[];
  limits(panel: Panel): Limits;
  scheduleMeasure(): void;
  register(panel: Panel): () => void;
  panelHandle(panel: Panel): ResizablePanelHandle;
  split(handle: HTMLDivElement): number;
  dividerDelta(
    split: number,
    delta: number,
    original?: readonly number[],
  ): void;
  resetDivider(split: number): void;
  toggleDivider(split: number): void;
  startDrag(finish: () => void): readonly number[] | undefined;
  finishDrag(original: readonly number[]): void;
  pointerScale(): number;
}>();

export function useGroup() {
  const group = useContext(Group);
  if (!group)
    throw new Error("Resizable panels and handles require a panel group");
  return group;
}
