import { smoothHooks } from "@/core/smoothHooks";
import { noteTerminalHostResize } from "@/core/terminalResizeGesture";
import {
  subscribeTerminalResizeInteraction,
  terminalResizeInteractionActive,
} from "@/core/terminalResizeInteraction";
import { CanvasBackingStore, type GestureGrowth } from "./CanvasBackingStore";
import { DevicePixelRatioMonitor } from "./DevicePixelRatioMonitor";
import {
  type CssSize,
  gestureBackingBound,
  measureGestureBackingEnvironment,
  windowInnerSize,
} from "./gestureBacking";
import {
  clampToCanvas,
  type CssRect,
  cssRectsEqual,
  type DeviceRect,
  deviceRectsEqual,
  snapPaneRect,
} from "./PaneRects";
import { snapOffsetCss } from "./TerminalFit";
import { devicePixelScale } from "./terminalVisuals";
import type { WebGpuSharedResources } from "./WebGpuSharedResources";
import {
  GEOMETRY_CHECK_INTERVAL_MS,
  HIDE_DELAY_MS,
  type PaneBinding,
  type PaneState,
  type WindowCanvasConfiguration,
  type WindowCanvasHooks,
  type WindowCanvasPane,
  type WindowCanvasStats,
  type WindowFrameResult,
  type WindowFrameStart,
  rgbClear,
  textureLimit,
} from "./windowCanvasTypes";

export {
  type WindowCanvasConfiguration,
  type WindowCanvasPane,
  type PaneBinding,
  type WindowFrameStart,
  type WindowFrameResult,
  type WindowCanvasStats,
  findTerminalArea,
  HIDE_DELAY_MS,
  GEOMETRY_CHECK_INTERVAL_MS,
  windowFrameNeeded,
} from "./windowCanvasTypes";

export class WebGpuWindowCanvas {
  readonly #hooks: WindowCanvasHooks;
  readonly canvas: HTMLCanvasElement;
  readonly #context: GPUCanvasContext;
  readonly #backing: CanvasBackingStore;
  readonly #panes = new Map<WindowCanvasPane, PaneState>();
  readonly #observer: ResizeObserver;
  readonly #pixelRatioMonitor: DevicePixelRatioMonitor;
  readonly #unsubscribeGesture: () => void;
  #area: HTMLElement | null = null;
  #areaCss: CssRect | null = null;
  #areaDevice: { width: number; height: number } | null = null;
  #scale = devicePixelScale();
  #generation: number;
  #textureLimit: number;
  #gestureActive = terminalResizeInteractionActive();
  #gestureStartInner: CssSize = windowInnerSize();
  #layoutStale = true;
  #dirty = true;
  #shown = false;
  #hideTimer: ReturnType<typeof setTimeout> | null = null;
  #lastGeometryCheck = Number.NEGATIVE_INFINITY;
  #reallocations = 0;
  #frames = 0;
  #geometryChecks = 0;
  #geometryCorrections = 0;
  #reconfigurations = 0;
  #disposed = false;

  constructor(
    configuration: WindowCanvasConfiguration,
    hooks: WindowCanvasHooks,
  ) {
    const canvas = document.createElement("canvas");
    canvas.setAttribute("aria-hidden", "true");
    canvas.setAttribute("data-tyller-terminal-canvas", "");
    canvas.style.cssText =
      "position:absolute;left:0;top:0;display:block;pointer-events:none;visibility:hidden;";
    const context = canvas.getContext("webgpu");
    if (!context) throw new Error("WebGPU canvas context is unavailable");
    try {
      context.configure({
        device: configuration.device,
        format: configuration.format,
        alphaMode: "opaque",
      });
    } catch (error) {
      // Never presented, so nothing is retained by dropping it.
      context.unconfigure();
      canvas.width = 1;
      canvas.height = 1;
      throw error;
    }
    this.#hooks = hooks;
    this.canvas = canvas;
    this.#context = context;
    this.#generation = configuration.generation;
    this.#textureLimit = textureLimit(configuration.device);
    this.#backing = new CanvasBackingStore(canvas);
    this.#observer = new ResizeObserver(() => {
      if (!this.#area) return;
      noteTerminalHostResize(this);
      this.#measureArea();
    });
    this.#pixelRatioMonitor = new DevicePixelRatioMonitor(() =>
      this.#measureArea(),
    );
    this.#unsubscribeGesture = subscribeTerminalResizeInteraction((active) => {
      this.#gestureActive = active;
      if (active) {
        this.#gestureStartInner = windowInnerSize();
        return;
      }
      // The gesture is over: shrink the backing to the area, once.
      this.#restage();
      this.#requestFrame();
    });
  }

  get hostArea(): HTMLElement | null {
    return this.#area;
  }

  get paneCount(): number {
    return this.#panes.size;
  }

  /**
   * Places the canvas first in the area (so the panes' DOM paints above it) and starts
   * following the area's size. The same element moves to a new area when the old one is gone.
   */
  mount(area: HTMLElement): void {
    if (this.#area === area) return;
    if (this.#area) {
      this.#observer.disconnect();
      this.#pixelRatioMonitor.stop();
      window.removeEventListener?.("resize", this.#handleWindowResize);
    }
    this.#area = area;
    area.insertBefore(this.canvas, area.firstChild);
    try {
      this.#observer.observe(area, { box: "device-pixel-content-box" });
    } catch {
      this.#observer.observe(area);
    }
    window.addEventListener?.("resize", this.#handleWindowResize);
    this.#pixelRatioMonitor.start();
    this.#measureArea();
    this.#layoutStale = true;
    this.#dirty = true;
  }

  addPane(pane: WindowCanvasPane, host: HTMLElement): PaneBinding {
    const state: PaneState = {
      host,
      css: null,
      rect: null,
      drawn: false,
      missedResize: false,
    };
    this.#panes.set(pane, state);
    this.#layoutStale = true;
    this.#dirty = true;
    return {
      setBounds: (bounds) => {
        if (!this.#panes.has(pane) || cssRectsEqual(state.css, bounds)) return;
        if (__TYLLER_BENCH__ && pane.benchId !== undefined)
          smoothHooks()?.rect(pane.benchId, performance.now());
        state.css = bounds;
        this.#layoutStale = true;
      },
      rect: () => state.rect,
      invalidate: () => {
        if (!this.#panes.has(pane)) return;
        this.#dirty = true;
      },
    };
  }

  removePane(pane: WindowCanvasPane): void {
    if (!this.#panes.delete(pane)) return;
    this.#layoutStale = true;
    this.#dirty = true;
    if (this.#panes.size === 0) this.#hide();
  }

  hasPane(pane: WindowCanvasPane): boolean {
    return this.#panes.has(pane);
  }

  firstPane(): WindowCanvasPane | undefined {
    return this.#panes.keys().next().value;
  }

  /** True while something outside the panes asks for a redraw. */
  get isDirty(): boolean {
    return this.#dirty;
  }

  /** The window must draw again (resumed from a pause, a device change). */
  markDirty(): void {
    this.#dirty = true;
  }

  /** The canvas now belongs to a replacement device: same element, same swapchain. */
  reconfigure(configuration: WindowCanvasConfiguration): void {
    if (this.#disposed || configuration.generation === this.#generation) return;
    const limit = textureLimit(configuration.device);
    this.#backing.prepareForDevice(limit, this.#scale);
    this.#context.configure({
      device: configuration.device,
      format: configuration.format,
      alphaMode: "opaque",
    });
    this.#generation = configuration.generation;
    this.#textureLimit = limit;
    this.#reconfigurations += 1;
    this.#layoutStale = true;
    this.#restage();
    this.#dirty = true;
    // Reconfiguring cleared the canvas, and the panes cover it again (`handleDeviceLoss`):
    // each one is revealed anew by the first frame the replacement device draws for it.
    for (const state of this.#panes.values()) state.drawn = false;
  }

  /**
   * Applies the layout the callbacks measured since the last frame: commits the backing store
   * and recomputes every pane's device rectangle. Reads no DOM.
   */
  beginFrame(): WindowFrameStart {
    const benchStart = __TYLLER_BENCH__ ? performance.now() : 0;
    const reallocated = this.#backing.commit();
    if (reallocated) {
      if (__TYLLER_BENCH__) {
        const now = performance.now();
        smoothHooks()?.realloc(
          now,
          now - benchStart,
          this.canvas.width,
          this.canvas.height,
          this.#gestureActive,
          this.#areaDevice
            ? `${this.#areaDevice.width}x${this.#areaDevice.height}`
            : "-",
        );
      }
      this.#reallocations += 1;
      this.#layoutStale = true;
    }
    const moved: WindowCanvasPane[] = [];
    if (this.#layoutStale) {
      this.#layoutStale = false;
      const area = this.#areaCss;
      const size = this.#backing.size;
      for (const [pane, state] of this.#panes) {
        const next =
          area && state.css
            ? clampToCanvas(
                snapPaneRect(state.css, area, this.#scale),
                size.width,
                size.height,
              )
            : null;
        // A smaller host on a higher-density display can have the same device rect.
        const fit =
          state.css &&
          pane.recoverFit?.(state.css, this.#scale, state.missedResize);
        state.missedResize = false;
        if (!fit && deviceRectsEqual(next, state.rect)) {
          if (__TYLLER_BENCH__ && pane.benchId !== undefined)
            smoothHooks()?.unchanged(pane.benchId);
          continue;
        }
        state.rect = next;
        moved.push(pane);
      }
    }
    return { reallocated, moved };
  }

  /** Takes and clears the "something outside the panes changed" flag. */
  consumeDirty(): boolean {
    const dirty = this.#dirty;
    this.#dirty = false;
    return dirty;
  }

  drawableCount(): number {
    let count = 0;
    for (const [pane, state] of this.#panes) {
      if (state.rect && pane.drawable()) count += 1;
    }
    return count;
  }

  /**
   * Clears the canvas and draws every drawable pane into its rectangle. Call only after
   * `windowFrameNeeded`: it acquires the canvas texture.
   */
  encode(
    encoder: GPUCommandEncoder,
    resources: WebGpuSharedResources,
  ): WindowFrameResult {
    let clear: GPUColor | null = null;
    const drawable: Array<[WindowCanvasPane, PaneState]> = [];
    for (const entry of this.#panes) {
      if (!entry[1].rect || !entry[0].drawable()) continue;
      drawable.push(entry);
      clear ??= rgbClear(entry[0].background());
    }
    if (!clear) return { drawn: 0, revealed: [] };
    const pass = encoder.beginRenderPass({
      label: "Tyller terminal window pass",
      colorAttachments: [
        {
          view: this.#context.getCurrentTexture().createView(),
          clearValue: clear,
          loadOp: "clear",
          storeOp: "store",
        },
      ],
    });
    const revealed: WindowCanvasPane[] = [];
    for (const [pane, state] of drawable) {
      const rect = state.rect as DeviceRect;
      pass.setViewport(rect.x, rect.y, rect.width, rect.height, 0, 1);
      pass.setScissorRect(rect.x, rect.y, rect.width, rect.height);
      pane.encode(pass, resources);
      if (!state.drawn) {
        state.drawn = true;
        revealed.push(pane);
      }
    }
    pass.end();
    if (__TYLLER_BENCH__) {
      const now = performance.now();
      for (const [pane] of drawable)
        if (pane.benchId !== undefined) smoothHooks()?.drawn(pane.benchId, now);
    }
    this.#frames += 1;
    this.#show();
    return { drawn: drawable.length, revealed };
  }

  /**
   * Recover missed size, position or scale changes at most once a second,
   * and only while producing frames. Idle windows do no work.
   */
  verifyGeometry(now: number): void {
    if (
      !this.#area ||
      now - this.#lastGeometryCheck < GEOMETRY_CHECK_INTERVAL_MS
    )
      return;
    this.#lastGeometryCheck = now;
    this.#geometryChecks += 1;
    if (this.#readAreaRect()) this.#geometryCorrections += 1;
    for (const state of this.#panes.values()) {
      const rect = state.host.getBoundingClientRect();
      const next: CssRect = {
        left: rect.left,
        top: rect.top,
        width: rect.width,
        height: rect.height,
      };
      if (cssRectsEqual(state.css, next)) continue;
      // Count corrections only after the pane has its first measurement.
      if (state.css) {
        this.#geometryCorrections += 1;
        if (state.css.width !== next.width || state.css.height !== next.height)
          state.missedResize = true;
      }
      state.css = next;
      this.#layoutStale = true;
    }
    if (this.#layoutStale) this.#dirty = true;
  }

  diagnostics(): WindowCanvasStats {
    let drawable = 0;
    for (const [pane, state] of this.#panes) {
      if (state.rect && pane.drawable()) drawable += 1;
    }
    return {
      width: this.canvas.width,
      height: this.canvas.height,
      colorBytes: this.canvas.width * this.canvas.height * 4,
      panes: this.#panes.size,
      drawable,
      reallocations: this.#reallocations,
      frames: this.#frames,
      geometryChecks: this.#geometryChecks,
      geometryCorrections: this.#geometryCorrections,
      gestureActive: this.#gestureActive,
      reconfigured: this.#reconfigurations,
    };
  }

  /** Final teardown, only when the runtime itself goes away for good. */
  dispose(): void {
    if (this.#disposed) return;
    this.#disposed = true;
    this.#observer.disconnect();
    this.#pixelRatioMonitor.stop();
    this.#unsubscribeGesture();
    if (this.#hideTimer !== null) clearTimeout(this.#hideTimer);
    window.removeEventListener?.("resize", this.#handleWindowResize);
    this.#panes.clear();
    this.#context.unconfigure();
    this.canvas.remove();
    this.#area = null;
  }

  readonly #handleWindowResize = (): void => {
    this.#measureArea();
  };

  #measureArea(): void {
    if (!this.#area) return;
    this.#readAreaRect();
    this.#requestFrame();
  }

  /**
   * Observers and the periodic check stage the same layout. A display change
   * can affect both the backing and the snap offset without changing the CSS box.
   * Only beginFrame commits the backing, including when a check repairs it.
   */
  #readAreaRect(): boolean {
    const area = this.#area;
    if (!area) return false;
    const rect = area.getBoundingClientRect();
    const next: CssRect = {
      left: rect.left,
      top: rect.top,
      width: rect.width,
      height: rect.height,
    };
    const scale = devicePixelScale();
    if (scale === this.#scale && cssRectsEqual(this.#areaCss, next))
      return false;
    this.#areaCss = next;
    this.#scale = scale;
    this.#applyPosition(next);
    // Round up to cover the area. The host clips the surplus.
    this.#areaDevice = {
      width: Math.ceil(next.width * scale - 1e-6),
      height: Math.ceil(next.height * scale - 1e-6),
    };
    this.#layoutStale = true;
    this.#restage();
    return true;
  }

  #applyPosition(area: CssRect): void {
    const offset = snapOffsetCss(area.left, area.top, this.#scale);
    // A fractional transform resamples Chromium's already pixel-snapped canvas layer.
    // Position in layout instead, so snapping happens once, before compositing.
    const left = `${offset.x}px`;
    const top = `${offset.y}px`;
    if (this.canvas.style.left !== left) this.canvas.style.left = left;
    if (this.canvas.style.top !== top) this.canvas.style.top = top;
  }

  #restage(): void {
    const device = this.#areaDevice;
    const area = this.#area;
    if (!device || !area || device.width < 1 || device.height < 1) return;
    this.#backing.stage(
      device.width,
      device.height,
      this.#scale,
      this.#gestureGrowth(area),
      this.#textureLimit,
    );
    this.#layoutStale = true;
  }

  /** During a drag the canvas never shrinks and grows once, to the bound the drag cannot exceed. */
  #gestureGrowth(area: HTMLElement): GestureGrowth | undefined {
    if (!this.#gestureActive) return undefined;
    return () =>
      gestureBackingBound(
        measureGestureBackingEnvironment(
          area,
          this.#gestureStartInner,
          this.#scale,
          this.#textureLimit,
        ),
      );
  }

  #requestFrame(): void {
    this.#dirty = true;
    this.#hooks.requestFrame();
  }

  #show(): void {
    if (this.#hideTimer !== null) clearTimeout(this.#hideTimer);
    this.#hideTimer = null;
    if (this.#shown) return;
    this.#shown = true;
    this.canvas.style.visibility = "visible";
  }

  /**
   * Hides the canvas once no pane has used it for a moment. A tab switch removes the old panes
   * just before the new ones join, and toggling the visibility of a presented WebGPU canvas
   * makes the engine rebuild its layer, so a switch must not toggle it.
   */
  #hide(): void {
    if (!this.#shown || this.#hideTimer !== null) return;
    this.#hideTimer = setTimeout(() => {
      this.#hideTimer = null;
      if (this.#panes.size > 0) return;
      this.#shown = false;
      this.canvas.style.visibility = "hidden";
    }, HIDE_DELAY_MS);
  }
}
