import { isPrimaryModifierPressed } from "@/core/platform";
import { bindTerminalInteraction } from "@/features/terminal/ghostty/input/terminalInteraction";
import type { TerminalLinkHit } from "../core/terminalLinks";
import {
  type DeferredTerminalLinks,
  deferTerminalLinks,
} from "../core/terminalLinksLoader";
import type { GhosttyTerminalModelApi } from "../ghosttyTerminalModel";
import { GhosttySearchController } from "../search/GhosttySearchController";
import { TerminalSelectionController } from "../selection/TerminalSelectionController";
import { createSurfaceDom, type SurfaceDom } from "./createSurfaceDom";
import type { SurfaceState } from "./SurfaceState";
import { TerminalScrollbarSync } from "./terminalScrollbar";
import { rgbToCss } from "./terminalVisuals";

type SurfaceViewOptions = {
  readonly model: GhosttyTerminalModelApi;
  readonly onRequestFocus?: () => void;
  readonly onOpenLink?: (link: TerminalLinkHit) => void;
};

type SurfaceViewHooks = {
  /** CSS pixels the drawn grid is moved up inside the pane. */
  readonly gridShiftY: () => number;
  readonly onSelectionChange: () => void;
  readonly onSearchChange: () => void;
  /** The user touched the pane: draw it at display rate. */
  readonly onInteraction: () => void;
};

/**
 * The part of a surface that is the same whichever renderer draws it: its elements, and the
 * selection, links, search and scrollbar over them.
 */
export class SurfaceView {
  readonly selection: TerminalSelectionController;
  readonly search: GhosttySearchController;
  readonly links: DeferredTerminalLinks;
  readonly scrollbarSync = new TerminalScrollbarSync();
  readonly dom: SurfaceDom;
  scrollbarViewportHeight = 0;
  private contentRevision: number;
  private readonly unsubscribeInteraction: () => void;

  constructor(
    renderer: "webgpu" | "webgl",
    private readonly state: SurfaceState,
    private readonly options: SurfaceViewOptions,
    private readonly hooks: SurfaceViewHooks,
  ) {
    const { model } = options;
    this.contentRevision = model.revision();
    this.dom = createSurfaceDom(renderer);
    const { root, scrollbar } = this.dom;
    this.unsubscribeInteraction = bindTerminalInteraction(
      root,
      this.handleInteraction,
    );
    this.selection = new TerminalSelectionController({
      model,
      target: root,
      cellSize: () => this.cellSize(),
      gridShiftY: hooks.gridShiftY,
      shouldIgnoreTarget: (target) =>
        target instanceof Node && scrollbar.contains(target),
      onChange: hooks.onSelectionChange,
    });
    root.style.cursor = "text";
    this.links = deferTerminalLinks({
      target: root,
      keyTarget: window,
      isModifier: isPrimaryModifierPressed,
      model,
      scrollbar,
      geometry: () => ({
        cellWidth: state.metrics.cellWidth,
        cellHeight: state.metrics.cellHeight,
        shiftY: hooks.gridShiftY(),
        color: rgbToCss(state.theme.foreground),
      }),
      onActivate: (hit) => options.onOpenLink?.(hit),
    });
    this.search = new GhosttySearchController(model, hooks.onSearchChange);
    root.addEventListener("pointerdown", this.handlePointerDown);
    scrollbar.addEventListener("scroll", this.handleScroll);
  }

  cellSize(): { readonly width: number; readonly height: number } {
    const { cellWidth, cellHeight } = this.state.metrics;
    return { width: cellWidth, height: cellHeight };
  }

  focus(): void {
    if (!this.state.host || !this.state.visible) return;
    this.dom.input.focus({ preventScroll: true });
  }

  selectionText(): string | null {
    this.selection.reconcile();
    return this.selection.text();
  }

  selectionTextAsync(): Promise<string> | null {
    this.selection.reconcile();
    return this.selection.textAsync();
  }

  /** The model's content changed: what was found in it is stale. */
  invalidate(): void {
    this.links.invalidate();
    this.search.invalidate();
  }

  /** Follows the model before a frame is drawn from it. */
  sync(): void {
    const revision = this.options.model.revision();
    if (revision !== this.contentRevision) {
      this.contentRevision = revision;
      this.links.invalidate();
    }
    this.selection.reconcile();
    this.search.refreshOverlay();
    this.updateScrollbar();
  }

  updateScrollbar(): void {
    if (!this.state.showing) return;
    this.scrollbarSync.sync(
      this.scrollbarViewportHeight,
      this.dom.scrollbar,
      this.dom.scrollbarContent,
      this.options.model,
      this.state.metrics.cellHeight,
    );
  }

  suspend(): void {
    this.search.suspend();
    this.selection.suspend();
  }

  dispose(): void {
    this.search.dispose();
    this.selection.dispose();
    this.scrollbarSync.dispose();
    this.unsubscribeInteraction();
    this.dom.root.removeEventListener("pointerdown", this.handlePointerDown);
    this.links.dispose();
    this.dom.scrollbar.removeEventListener("scroll", this.handleScroll);
  }

  private readonly handlePointerDown = (): void => {
    if (this.options.onRequestFocus) this.options.onRequestFocus();
    else this.focus();
  };

  private readonly handleInteraction = (): void => {
    if (this.state.showing) this.hooks.onInteraction();
  };

  // Only an actual change of row should take the viewport off the bottom.
  private readonly handleScroll = (): void => {
    if (!this.state.showing) return;
    const offset = this.scrollbarSync.readScrollOffset();
    if (offset === null) return;
    this.handleInteraction();
    this.options.model.scrollTo(offset);
  };
}
