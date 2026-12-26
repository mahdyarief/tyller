import { subscribeWindowPresentation } from "@/core/windowPresentation";
import type { WindowPresentation } from "@/core/WindowPresentationPolicy";
import type { TerminalSurface } from "@/features/terminal/backend/contracts";
import { noteTerminalHostResize } from "@/core/terminalResizeGesture";
import { subscribeTerminalResizeInteraction } from "@/core/terminalResizeInteraction";
import { DevicePixelRatioMonitor } from "../gpu/DevicePixelRatioMonitor";
import { SurfaceBlink } from "../gpu/SurfaceBlink";
import { SurfaceState } from "../gpu/SurfaceState";
import { SurfaceView } from "../gpu/SurfaceView";
import type {
  TerminalFontMetrics,
  TerminalGpuTheme,
} from "../gpu/terminalVisuals";
import {
  metricsEqual,
  metricsForScale,
  rgbToCss,
} from "../gpu/terminalVisuals";
import { currentTextContrast } from "../gpu/textContrast";
import type { GhosttySearchController } from "../search/GhosttySearchController";
import { WebGlSurfaceFit } from "./WebGlSurfaceFit";
import { WebGlPoolExhaustedError } from "./WebGlPoolExhaustedError";
import {
  getWebGlTerminalRuntime,
  type WebGlRuntimeSurface,
  type WebGlTerminalRuntime,
} from "./WebGlTerminalRuntime";
import type { WebGlCellRenderer } from "./WebGlCellRenderer";
import {
  type WebGlTerminalSurfaceOptions,
  type WebGlTerminalSurfaceStats,
  toError,
} from "./webGlSurfaceDom";

export type {
  WebGlTerminalSurfaceOptions,
  WebGlTerminalSurfaceStats,
} from "./webGlSurfaceDom";

export class WebGlTerminalSurface
  implements TerminalSurface, WebGlRuntimeSurface
{
  readonly backend = "ghostty-webgl" as const;

  private readonly state: SurfaceState;
  private readonly view: SurfaceView;
  private readonly blink: SurfaceBlink;
  private readonly resizeObserver: ResizeObserver;
  private readonly unsubscribeDamage: () => void;
  private readonly unsubscribeResizeInteraction: () => void;
  private readonly runtime: WebGlTerminalRuntime;
  private readonly pixelRatioMonitor: DevicePixelRatioMonitor;
  private readonly fit: WebGlSurfaceFit;
  private renderer: WebGlCellRenderer | null = null;
  private frameCount = 0;
  private rendererRecoveryCount = 0;
  private consecutiveRendererErrors = 0;
  private recoveringRenderer = false;
  private readonly unsubscribePresentation: () => void;
  private disposed = false;

  constructor(private readonly options: WebGlTerminalSurfaceOptions) {
    this.runtime = getWebGlTerminalRuntime();
    const state = new SurfaceState(options.metrics, options.theme);
    const schedule = () => this.runtime.schedule(this);
    this.state = state;
    this.pixelRatioMonitor = new DevicePixelRatioMonitor(() => {
      try {
        this.fit.fitNow();
      } catch (error) {
        this.handleRendererError(toError(error));
      }
    });
    options.model.setCursorOptions(options.cursorStyle, options.cursorBlink);
    this.view = new SurfaceView("webgl", state, options, {
      gridShiftY: () => this.gridShiftY(),
      onSelectionChange: () => {
        if (!this.fit.resizeSync.applying) schedule();
      },
      onSearchChange: () => {
        if (this.fit.resizeSync.applying) return;
        this.renderer?.resetModel();
        schedule();
      },
      onInteraction: () => this.runtime.interact(this),
    });
    this.blink = new SurfaceBlink(state, options.cursorBlink, false, schedule);
    this.fit = new WebGlSurfaceFit(state, this.view, options, {
      renderer: () => this.renderer,
      replaceRenderer: () => {
        this.runtime.release(this);
        try {
          this.acquireRenderer();
          return true;
        } catch (error) {
          this.handleRendererError(toError(error));
          return false;
        }
      },
      schedule,
    });
    this.updateRootBackground();

    this.resizeObserver = new ResizeObserver((entries) => {
      const bounds = entries[entries.length - 1]?.contentRect;
      if (bounds) noteTerminalHostResize(this);
      this.fit.request(bounds);
    });
    this.unsubscribeDamage = options.model.subscribeDamage(() => {
      if (!state.showing) return;
      this.blink.cursorVisible = true;
      this.blink.textVisible = true;
      this.view.invalidate();
      if (!this.fit.resizeSync.applying) schedule();
      this.blink.armCursor();
    });
    this.unsubscribeResizeInteraction = subscribeTerminalResizeInteraction(
      (active) => {
        state.resizeInteractionActive = active;
        if (active) this.fit.gestureStarted();
        else this.fit.gestureEnded();
      },
    );
    this.unsubscribePresentation = subscribeWindowPresentation(
      this.handleVisibilityChange,
    );
  }

  attach(container: HTMLElement): void {
    this.assertLive();
    if (this.state.host === container) return;
    if (this.state.host) this.detach();
    this.state.host = container;
    container.appendChild(this.view.dom.root);
    this.fit.syncScale();
    this.view.scrollbarSync.forget();
    this.pixelRatioMonitor.start();
    this.resizeObserver.observe(container);
    if (this.state.visible && !this.state.documentSuspended) {
      try {
        this.acquireRenderer();
        this.fit.fitNow();
      } catch (error) {
        this.handleRendererError(toError(error));
        return;
      }
    }
    this.view.updateScrollbar();
    if (this.state.visible && !this.state.documentSuspended)
      this.runtime.schedule(this);
  }

  detach(): void {
    if (!this.state.host) return;
    this.resizeObserver.disconnect();
    this.fit.queue.clear();
    this.pixelRatioMonitor.stop();
    this.blink.clear();
    this.runtime.release(this);
    this.renderer = null;
    this.view.dom.root.remove();
    this.state.host = null;
  }

  focus(): void {
    this.view.focus();
  }

  handleWindowFocus(focused: boolean): void {
    this.blink.handleWindowFocus(focused);
  }

  setFocused(focused: boolean): void {
    if (this.state.focused === focused) return;
    this.state.focused = focused;
    this.blink.showCursor();
  }

  setVisible(visible: boolean): void {
    if (this.state.visible === visible) return;
    this.state.visible = visible;
    this.view.scrollbarSync.invalidate();
    this.view.dom.root.style.visibility = visible ? "visible" : "hidden";
    if (visible) {
      if (!this.state.documentSuspended) this.view.search.resume();
      if (this.state.host && !this.renderer && !this.state.documentSuspended) {
        this.fit.syncScale();
        try {
          this.acquireRenderer();
          this.fit.fitNow();
        } catch (error) {
          this.handleRendererError(toError(error));
          return;
        }
      }
      this.renderer?.resetModel();
      this.runtime.schedule(this);
      this.blink.armCursor();
    } else {
      this.blink.clear();
      this.blink.textVisible = true;
      this.view.suspend();
      this.runtime.release(this);
      this.renderer = null;
      this.options.model.releasePresentationResources();
    }
  }

  setCursorOptions(blink: boolean, style: "block" | "underline" | "bar"): void {
    this.options.model.setCursorOptions(style, blink);
    this.blink.cursorBlinking = blink;
    this.blink.showCursor();
  }

  setTheme(theme: TerminalGpuTheme): void {
    this.state.theme = theme;
    this.updateRootBackground();
    if (!this.renderer || !this.state.host || this.state.documentSuspended)
      return;
    try {
      this.acquireRenderer().resetModel();
      this.runtime.schedule(this);
    } catch (error) {
      this.handleRendererError(toError(error));
    }
  }

  setFontMetrics(metrics: TerminalFontMetrics): void {
    const next = metricsForScale(metrics, this.fit.scale);
    if (metricsEqual(this.state.metrics, next)) return;
    this.state.metrics = next;
    if (this.renderer && this.state.host && !this.state.documentSuspended) {
      try {
        this.acquireRenderer();
        this.fit.fitNow();
        this.renderer?.resetModel();
        this.runtime.schedule(this);
      } catch (error) {
        this.handleRendererError(toError(error));
      }
    }
    this.view.updateScrollbar();
  }

  cellSize(): { readonly width: number; readonly height: number } {
    return this.view.cellSize();
  }

  /** The fallback draws its grid top-anchored during a gesture: nothing is shifted. */
  gridShiftY(): number {
    return 0;
  }

  setCursorEnabled(enabled: boolean): void {
    if (this.blink.cursorEnabled === enabled) return;
    this.blink.cursorEnabled = enabled;
    this.blink.showCursor();
  }

  getSelection(): string | null {
    return this.view.selectionText();
  }

  getSelectionAsync(): Promise<string> | null {
    return this.view.selectionTextAsync();
  }

  searchController(): GhosttySearchController {
    return this.view.search;
  }

  inputElement(): HTMLTextAreaElement {
    return this.view.dom.input;
  }

  eventTarget(): HTMLElement {
    return this.view.dom.root;
  }

  requestFrame(): void {
    this.runtime.schedule(this);
  }

  isFocused(): boolean {
    return this.state.focused;
  }

  renderFrame(renderer: WebGlCellRenderer): boolean {
    if (this.disposed || !this.state.showing) return false;
    this.fit.applyQueued();
    if (renderer !== this.renderer) {
      this.runtime.schedule(this);
      return false;
    }
    if (this.options.model.deferPresentation()) return false;
    this.view.sync();
    const cursor = this.options.model.cursor();
    this.blink.nativeCursorVisible =
      cursor.visible &&
      cursor.x >= 0 &&
      cursor.x < this.options.model.cols &&
      cursor.y >= 0 &&
      cursor.y < this.options.model.rows;
    this.blink.cursorBlinking = cursor.blinking;
    this.blink.armCursor();
    const rendered = renderer.render({
      model: this.options.model,
      damage: this.options.model.consumeDamage(),
      cursorVisible: this.blink.cursorEnabled && this.blink.cursorVisible,
      textBlinkVisible: this.blink.textVisible,
      selection: this.view.selection.normalizedBounds(),
      searchMatchAt: (row, column) => this.view.search.matchAt(row, column),
    });
    this.blink.hasBlinkingText = renderer.hasBlinkingCells;
    this.blink.syncText();
    if (!rendered) {
      this.options.onFrame?.();
      return false;
    }
    this.consecutiveRendererErrors = 0;
    this.frameCount += 1;
    if (this.frameCount === 1) this.options.onFirstFrame?.();
    this.options.onFrame?.();
    return true;
  }

  handleRendererError(error: Error): void {
    if (this.disposed) return;
    this.discardRenderer();
    this.blink.clear();
    if (this.state.documentSuspended) return;
    if (
      error instanceof WebGlPoolExhaustedError ||
      this.recoveringRenderer ||
      this.consecutiveRendererErrors > 0 ||
      !this.state.visible ||
      !this.state.host
    ) {
      this.options.onError(error);
      return;
    }

    this.consecutiveRendererErrors += 1;
    this.recoveringRenderer = true;
    try {
      this.acquireRenderer();
      this.fit.fitNow();
      this.renderer?.resetModel();
      this.rendererRecoveryCount += 1;
      this.runtime.schedule(this);
    } catch (recoveryError) {
      this.discardRenderer();
      this.options.onError(
        new Error(
          `WebGL renderer recovery failed after ${error.message}: ${toError(recoveryError).message}`,
        ),
      );
    } finally {
      this.recoveringRenderer = false;
    }
  }

  diagnostics(): WebGlTerminalSurfaceStats {
    return {
      frames: this.frameCount,
      cols: this.options.model.cols,
      rows: this.options.model.rows,
      visible: this.state.visible,
      documentSuspended: this.state.documentSuspended,
      focused: this.state.focused,
      renderer: this.renderer?.diagnostics() ?? null,
      rendererRecoveries: this.rendererRecoveryCount,
      fit: this.fit.queue.diagnostics(),
    };
  }

  dispose(): void {
    if (this.disposed) return;
    this.detach();
    this.disposed = true;
    this.unsubscribeDamage();
    this.unsubscribeResizeInteraction();
    this.view.dispose();
    this.unsubscribePresentation();
  }

  private readonly handleVisibilityChange = ({
    visible,
    reclaim,
  }: WindowPresentation): void => {
    const wasSuspended = this.state.documentSuspended;
    this.state.documentSuspended = !visible;
    if (!visible) {
      this.blink.clear();
      this.blink.textVisible = true;
      this.view.suspend();
      if (reclaim) {
        this.options.model.releasePresentationResources();
        this.discardRenderer();
        this.runtime.trimForHiddenDocument();
      }
      return;
    }
    if (!wasSuspended || !this.state.visible || !this.state.host) return;
    this.view.search.resume();
    try {
      this.fit.syncScale();
      this.acquireRenderer();
      this.fit.fitNow();
      this.renderer?.requestPresentation();
      this.runtime.schedule(this);
      this.blink.armCursor();
    } catch (error) {
      this.handleRendererError(toError(error));
    }
  };

  private discardRenderer(): void {
    this.runtime.discard(this);
    this.renderer = null;
  }

  private acquireRenderer(): WebGlCellRenderer {
    // Reconfiguration may dispose the previous lease before throwing.
    this.renderer = null;
    const renderer = this.runtime.acquire(
      this,
      this.view.dom.root,
      this.profile(),
    );
    this.renderer = renderer;
    return renderer;
  }

  private profile() {
    return {
      metrics: this.state.metrics,
      theme: this.state.theme,
      scale: this.fit.scale,
      contrast: currentTextContrast(),
    } as const;
  }

  private updateRootBackground(): void {
    this.view.dom.root.style.backgroundColor = rgbToCss(
      this.state.theme.background,
    );
  }

  private assertLive(): void {
    if (this.disposed) throw new Error("WebGL terminal surface is disposed");
  }
}
