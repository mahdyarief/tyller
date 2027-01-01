import { smoothHooks } from "@/core/smoothHooks";
import { NO_IMAGES } from "@tyller/ghostty-core/protocol";
import type {
  GhosttyGpuFrame,
  GhosttyTerminalModelApi,
} from "../ghosttyTerminalModel";
import type { PaneWindow } from "./PaneWindow";
import { deviceRectsEqual } from "./paneRects";
import type { ScreenUniformState } from "./ScreenUniform";
import type { SurfaceBlink } from "./SurfaceBlink";
import { SurfaceGpuResources } from "./SurfaceGpuResources";
import type { SurfaceState } from "./SurfaceState";
import type { SurfaceView } from "./SurfaceView";
import type { RasterBudget } from "./TerminalGlyphMap";
import {
  cursorRect,
  decorationMetrics,
  leftOverhangPadding,
  NO_SELECTION,
  selectionUniform,
} from "./terminalGeometry";
import { devicePixelScale, metricsForScale } from "./terminalVisuals";
import { currentTextContrast } from "./textContrast";
import { WebGpuImages } from "./WebGpuImages";
import type { WebGpuSharedResources } from "./WebGpuSharedResources";
import type {
  WebGpuRuntimeSurface,
  WebGpuTerminalRuntime,
} from "./WebGpuTerminalRuntime";
import { MAX_WEBGPU_SURFACE_CELLS } from "./webGpuCellBuffer";
import type { WebGpuTerminalSurfaceOptions } from "./webGpuSurfaceDom";

/** Turns the model's frames into what the window canvas draws for one pane. */
export class PaneRenderer {
  frameCount = 0;
  runtimeGeneration = 0;
  private readonly images = new WebGpuImages();
  private readonly gpu: SurfaceGpuResources;
  private contrast = currentTextContrast();
  private forcePresent = true;
  private forceFullRedraw = true;
  private needsResync = true;
  /** A frame was prepared and its bind group is ready, so the window canvas can draw the pane. */
  private hasFrame = false;
  /** Glyph instances of the last prepared frame. */
  private drawCells = 0;
  /** What the uniform last held, kept to repack it when only the pane's rectangle moves. */
  private lastScreenState: ScreenUniformState | null = null;

  constructor(
    private readonly runtime: WebGpuTerminalRuntime,
    private readonly surface: WebGpuRuntimeSurface & {
      readonly benchId: number;
    },
    private readonly state: SurfaceState,
    private readonly view: SurfaceView,
    private readonly blink: SurfaceBlink,
    private readonly window: PaneWindow,
    private readonly options: WebGpuTerminalSurfaceOptions,
  ) {
    this.gpu = new SurfaceGpuResources(state, () => runtime.schedule(surface));
  }

  get initialized(): boolean {
    return this.gpu.initialized;
  }

  get ready(): boolean {
    return this.gpu.ready;
  }

  /** Device pixels the last frame's grid was moved up inside the pane. */
  get shiftY(): number {
    return this.lastScreenState?.shiftY ?? 0;
  }

  initialize(resources: WebGpuSharedResources): void {
    if (!this.state.host) return;
    try {
      this.state.metrics = metricsForScale(
        this.state.metrics,
        devicePixelScale(),
      );
      this.contrast = currentTextContrast();
      const { cols, rows } = this.options.model;
      this.gpu.initialize(
        this.runtime.acquireGlyphAtlas(this.state.metrics, this.surface),
        cols * rows,
        resources.device,
      );
      this.needsResync = true;
      this.forceFullRedraw = true;
      this.runtimeGeneration = resources.generation;
    } catch (error) {
      this.release();
      throw error;
    }
  }

  release(): void {
    this.images.release();
    this.gpu.release();
    this.hasFrame = false;
    this.lastScreenState = null;
    this.blink.hasBlinkingText = false;
    this.forceFullRedraw = true;
    this.needsResync = true;
  }

  /** The next prepared frame is drawn even if nothing in it changed. */
  requestRedraw(): void {
    this.forceFullRedraw = true;
  }

  /** The next prepared frame is drawn even if nothing in it changed (resumed from a pause). */
  requestPresentation(): void {
    this.forcePresent = true;
  }

  requestCompaction(): void {
    this.gpu.requestCompaction();
    this.forceFullRedraw = true;
  }

  get drawable(): boolean {
    return this.hasFrame && this.gpu.bound;
  }

  rebindAtlas(resources: WebGpuSharedResources): void {
    this.gpu.rebindAtlas(resources);
  }

  encode(pass: GPURenderPassEncoder, resources: WebGpuSharedResources): void {
    const { bindGroup } = this.gpu;
    if (!bindGroup) return;
    pass.setBindGroup(0, bindGroup);
    pass.setPipeline(resources.backgroundPipeline);
    pass.draw(3);
    if (this.images.draw(pass, resources.device, this.lastScreenState, false))
      pass.setBindGroup(0, bindGroup);
    pass.setPipeline(resources.glyphPipeline);
    pass.draw(6, this.drawCells);
    this.images.draw(pass, resources.device, this.lastScreenState, true);
  }

  /** Uploads the model's next frame; true when the pane's pixels differ from the last one. */
  prepare(
    resources: WebGpuSharedResources,
    budget: RasterBudget,
    gridHeld: boolean,
  ): boolean {
    const { gpu } = this;
    const { model } = this.options;
    const { device } = resources;
    if (!gpu.ready) return false;
    // The frame's cell view borrows WASM memory: upload it and scan it before
    // any other call into the model.
    const { atlasStale } = gpu;
    const resync = this.needsResync || atlasStale;
    const frame = model.consumeGpuFrame({ resync });
    this.needsResync = false;
    const expectedCells = frame.rows * frame.cols;
    if (expectedCells > MAX_WEBGPU_SURFACE_CELLS) {
      throw new Error(
        `Terminal surface exceeds ${MAX_WEBGPU_SURFACE_CELLS} visible cells`,
      );
    }
    if (gpu.prepareGlyphs(frame, atlasStale, resync, budget, this.hasFrame)) {
      return this.refreshHeldViewport(device);
    }
    const bufferReplaced = gpu.ensureCellCapacity(expectedCells, device);
    const cellsUploaded = gpu.uploadCells(
      frame,
      bufferReplaced || resync,
      device,
    );
    this.blink.hasBlinkingText = frame.blinkingCells !== 0;
    const glyphsChanged = gpu.uploadGlyphs(device);

    const cursor = model.cursor();
    const viewportOrigin = model.viewportOriginLine();
    this.blink.syncText();
    const searchChanged = gpu.updateSearchMask(this.view.search, device);
    const uniformChanged = this.updateScreenUniform(
      frame,
      cursor,
      viewportOrigin,
      gridHeld,
      device,
    );
    const bindingsChanged = gpu.updateBindGroup(resources);

    const imagesChanged = this.images.update(
      model.inlineImages?.() ?? NO_IMAGES,
      resources,
    );
    const redraw =
      imagesChanged ||
      frame.damage.kind !== "none" ||
      cellsUploaded ||
      glyphsChanged ||
      searchChanged ||
      uniformChanged ||
      bindingsChanged ||
      this.forcePresent ||
      this.forceFullRedraw;
    if (!redraw || !gpu.bindGroup) {
      this.options.onFrame?.();
      return false;
    }

    if (__TYLLER_BENCH__) {
      const now = performance.now();
      const { benchId } = this.surface;
      if (model.promptErased?.()) smoothHooks()?.blank(benchId, now);
      smoothHooks()?.shown(benchId, now, frame.cols, frame.rows);
    }
    this.drawCells = expectedCells;
    this.hasFrame = true;
    this.forceFullRedraw = false;
    this.forcePresent = false;
    this.frameCount += 1;
    if (this.frameCount === 1) this.options.onFirstFrame?.();
    this.options.onFrame?.();
    return true;
  }

  /**
   * While presentation is held the cells, glyph map and grid of the last frame stay as they
   * are, but the window canvas may still have moved or resized the pane's rectangle, and the
   * shader maps the grid onto that rectangle. Repacks the uniform for it.
   */
  refreshHeldViewport(device: GPUDevice): boolean {
    const state = this.lastScreenState;
    const rect = this.window.rect();
    if (!state || !rect || !this.gpu.initialized) return false;
    if (deviceRectsEqual(state.viewport, rect)) return false;
    // The held frame is the grid of the previous size: keep its shift (the cursor row stays on
    // screen, as during the gesture) but never past what the new rectangle leaves out.
    const deficit = Math.max(0, state.rows * state.cellHeight - rect.height);
    const shiftY = Math.min(state.shiftY, deficit);
    this.uploadScreen({ ...state, viewport: rect, shiftY }, device);
    return this.hasFrame;
  }

  diagnostics() {
    return this.gpu.diagnostics();
  }

  private updateScreenUniform(
    frame: GhosttyGpuFrame,
    cursor: ReturnType<GhosttyTerminalModelApi["cursor"]>,
    viewportOriginLine: number,
    gridHeld: boolean,
    device: GPUDevice,
  ): boolean {
    if (!this.gpu.initialized) return false;
    const { blink } = this;
    blink.nativeCursorVisible =
      cursor.visible &&
      cursor.x >= 0 &&
      cursor.x < frame.cols &&
      cursor.y >= 0 &&
      cursor.y < frame.rows;
    if (cursor.blinking !== blink.cursorBlinking) {
      blink.cursorBlinking = cursor.blinking;
      blink.cursorVisible = true;
    }
    blink.armCursor();
    const showCursor =
      blink.cursorEnabled && blink.cursorVisible && blink.nativeCursorVisible;
    const bounds = this.view.selection.normalizedBounds();
    const { metrics, theme } = this.state;
    const state: ScreenUniformState = {
      cols: frame.cols,
      rows: frame.rows,
      cellWidth: metrics.deviceCellWidth,
      cellHeight: metrics.deviceCellHeight,
      viewport: this.window.rect() ?? {
        x: 0,
        y: 0,
        width: frame.cols * metrics.deviceCellWidth,
        height: frame.rows * metrics.deviceCellHeight,
      },
      shiftY: 0,
      textBlinkVisible: blink.textVisible,
      searchActive: this.gpu.searchActive,
      cursor: showCursor ? cursorRect(cursor, cursor.style, metrics) : null,
      cursorColor: theme.cursor,
      cursorBlock: cursor.style === "block",
      cursorText: theme.cursorText,
      background: theme.background,
      selection: bounds
        ? selectionUniform(bounds, viewportOriginLine, frame.rows)
        : NO_SELECTION,
      selectionColor: theme.selection.color,
      selectionAlpha: theme.selection.alpha,
      decoration: decorationMetrics(metrics),
      leftOverhangPadding: leftOverhangPadding(
        metrics.font.letterSpacing,
        metrics.scale,
      ),
      contrast: this.contrast,
    };
    const shiftY = this.gridShift(state, cursor, gridHeld);
    if (__TYLLER_BENCH__ && blink.nativeCursorVisible) {
      // The cursor the application asked for, whatever phase its blink is in.
      const rect = cursorRect(cursor, cursor.style, metrics);
      const bottom = rect.y + rect.height - shiftY;
      smoothHooks()?.cursor(
        this.surface.benchId,
        bottom > 0 && bottom <= state.viewport.height + 1,
      );
    }
    return this.uploadScreen({ ...state, shiftY }, device);
  }

  /**
   * While the grid is waiting for a resize gesture to end, a pane that became shorter than its
   * grid shows the grid moved up, just enough to keep the cursor row on screen (a prompt at the
   * bottom stays visible, as in a native terminal) and never past the grid's own height.
   * Narrower panes clip on the right, taller or wider ones are padded with the background.
   */
  private gridShift(
    state: ScreenUniformState,
    cursor: ReturnType<GhosttyTerminalModelApi["cursor"]>,
    gridHeld: boolean,
  ): number {
    if (!this.state.resizeInteractionActive && !gridHeld) return 0;
    const cell = state.cellHeight;
    const deficit = state.rows * cell - state.viewport.height;
    if (deficit <= 0) return 0;
    const row = Math.min(state.rows - 1, Math.max(0, cursor.y));
    return Math.min(
      deficit,
      Math.max(0, (row + 1) * cell - state.viewport.height),
    );
  }

  private uploadScreen(state: ScreenUniformState, device: GPUDevice): boolean {
    if (this.gpu.initialized) this.lastScreenState = state;
    return this.gpu.uploadUniform(state, device);
  }
}
