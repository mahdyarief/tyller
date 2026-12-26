/**
 * Adapted from xterm.js's GlyphRenderer, RectangleRenderer, and WebglRenderer.
 * Copyright (c) 2018 The xterm.js authors. MIT licensed.
 */

import type { TerminalDamage } from "@/features/terminal/backend/contracts";
import {
  CanvasBackingStore,
  type GestureGrowth,
} from "../gpu/CanvasBackingStore";
import { drawWebGlFrame } from "./drawWebGlFrame";
import { WebGlCellModel } from "./WebGlCellModel";
import { WebGlGlyphAtlas } from "./WebGlGlyphAtlas";
import { WebGlRectangles } from "./WebGlRectangles";
import {
  CONTEXT_RESTORE_TIMEOUT_MS,
  GLYPH_FLOATS,
  MAX_SURFACE_CELLS,
  paintCanvasFrame,
  rendererProfileKey,
  type WebGlCellRendererStats,
  type WebGlRendererFrame,
  type WebGlRendererProfile,
} from "./webGlRendererModel";
import {
  createRendererResources,
  deleteRendererResources,
} from "./webGlResources";
import type { RendererResources } from "./webGlShaders";

export {
  type WebGlRendererProfile,
  type WebGlRendererFrame,
  type WebGlCellRendererStats,
  rendererProfileKey,
  resetGlyphGrid,
  nextWebGlCellCapacity,
} from "./webGlRendererModel";
export {
  COLOR_VERTEX_SHADER,
  COLOR_FRAGMENT_SHADER,
  GLYPH_VERTEX_SHADER,
  GLYPH_FRAGMENT_SHADER,
} from "./webGlShaders";

export class WebGlCellRenderer {
  readonly canvas = document.createElement("canvas");

  private readonly backingStore = new CanvasBackingStore(this.canvas);
  private readonly context: WebGL2RenderingContext | null;
  private readonly fallback: CanvasRenderingContext2D | null;

  private get gl(): WebGL2RenderingContext {
    if (!this.context) throw new Error("WebGL2 is not active");
    return this.context;
  }
  private resources: RendererResources | null = null;
  private profile: WebGlRendererProfile | null = null;
  private atlas: WebGlGlyphAtlas | null = null;
  private readonly cells = new WebGlCellModel();
  private readonly rectangles = new WebGlRectangles();
  private forcePresent = true;
  private lastTextBlinkVisible = true;
  private glyphInstanceCount = 0;
  private glyphGpuCapacity = 0;
  private forceFullRedraw = true;
  private contextLost = false;
  private viewportDirty = true;
  private contextRestoreTimer: number | null = null;
  private frameCount = 0;
  private uploadCount = 0;
  private uploadedGlyphBytes = 0;
  private contextRecoveryCount = 0;
  private backingStoreResizeCount = 0;
  private disposed = false;
  private onContextRestored: (() => void) | null = null;
  private onContextFailure: ((error: Error) => void) | null = null;

  constructor() {
    this.canvas.className = "block";
    this.canvas.setAttribute("aria-hidden", "true");
    const context = this.canvas.getContext("webgl2", {
      alpha: false,
      antialias: false,
      depth: false,
      desynchronized: true,
      failIfMajorPerformanceCaveat: false,
      powerPreference: "low-power",
      // WebKitGTK can repaint an idle pane from a cleared back buffer
      // when compositing is disabled (for example after a split).
      preserveDrawingBuffer:
        /Linux/.test(navigator.userAgent) &&
        /AppleWebKit/.test(navigator.userAgent) &&
        !/Chrome|Chromium|Android/.test(navigator.userAgent),
      stencil: false,
    });
    this.context = context;
    this.fallback = context
      ? null
      : this.canvas.getContext("2d", { alpha: false });
    if (!context) {
      if (!this.fallback)
        throw new Error(
          "WebGL2 is unavailable in this webview and Canvas 2D failed",
        );
      return;
    }
    this.resources = createRendererResources(this.gl);
    this.canvas.addEventListener("webglcontextlost", this.handleContextLost);
    this.canvas.addEventListener(
      "webglcontextrestored",
      this.handleContextRestored,
    );
  }

  configure(
    profile: WebGlRendererProfile,
    onContextRestored: () => void,
    onContextFailure: (error: Error) => void,
  ): void {
    this.assertLive();
    this.onContextRestored = onContextRestored;
    this.onContextFailure = onContextFailure;
    const fontChanged =
      !this.profile ||
      rendererProfileKey(this.profile) !== rendererProfileKey(profile);
    this.profile = profile;
    if (this.context && fontChanged && !this.contextLost) {
      this.atlas?.dispose();
      this.atlas = new WebGlGlyphAtlas(this.gl, profile.metrics, profile.scale);
      this.forceFullRedraw = true;
    }
  }

  attach(host: HTMLElement): void {
    this.assertLive();
    if (this.canvas.parentElement === host) return;
    this.canvas.remove();
    host.prepend(this.canvas);
    this.forceFullRedraw = true;
  }

  detach(): void {
    this.canvas.remove();
    this.onContextRestored = null;
    this.onContextFailure = null;
  }

  resize(
    cols: number,
    rows: number,
    deferCompaction = false,
    gesture?: GestureGrowth,
  ): boolean {
    this.assertLive();
    if (!this.profile) throw new Error("WebGL renderer is not configured");
    if (cols * rows > MAX_SURFACE_CELLS) {
      throw new RangeError(
        `Terminal surface exceeds ${MAX_SURFACE_CELLS} visible cells`,
      );
    }

    const changed = cols !== this.cells.cols || rows !== this.cells.rows;
    this.cells.cols = cols;
    this.cells.rows = rows;
    const width = Math.max(1, cols * this.profile.metrics.deviceCellWidth);
    const height = Math.max(1, rows * this.profile.metrics.deviceCellHeight);
    if (this.fallback) {
      const resized =
        this.canvas.width !== width || this.canvas.height !== height;
      if (resized) {
        this.canvas.width = width;
        this.canvas.height = height;
        this.backingStoreResizeCount++;
      }
      this.canvas.style.width = `${width / this.profile.scale}px`;
      this.canvas.style.height = `${height / this.profile.scale}px`;
      return changed || resized;
    }
    if (width !== this.cells.gridWidth || height !== this.cells.gridHeight) {
      this.cells.gridWidth = width;
      this.cells.gridHeight = height;
      this.viewportDirty = true;
    }
    const backingStoreChanged = this.backingStore.stage(
      width,
      height,
      this.profile.scale,
      gesture,
    );
    if (backingStoreChanged) this.viewportDirty = true;
    if (changed) {
      const { capacity } = this.cells;
      this.cells.layout();
      if (this.cells.capacity !== capacity) this.ensureGlyphGpuCapacity();
    }
    const capacityChanged = deferCompaction ? false : this.compactCells();
    if (changed || backingStoreChanged || capacityChanged) {
      this.forceFullRedraw = true;
    }
    return changed || backingStoreChanged || capacityChanged;
  }

  render(frame: WebGlRendererFrame): boolean {
    this.assertLive();
    if (this.fallback && this.profile && this.cells.cols && this.cells.rows) {
      paintCanvasFrame(this.fallback, frame, this.profile);
      this.frameCount++;
      return true;
    }
    if (
      this.contextLost ||
      !this.resources ||
      !this.profile ||
      !this.atlas ||
      this.cells.cols < 1 ||
      this.cells.rows < 1
    ) {
      return false;
    }
    const backingStoreChanged = this.backingStore.commit();
    if (backingStoreChanged) this.backingStoreResizeCount += 1;
    if (backingStoreChanged || this.viewportDirty) {
      // The backing store can retain slack. Anchor the visible grid at its top-left.
      this.gl.viewport(
        0,
        this.canvas.height - this.cells.gridHeight,
        this.cells.gridWidth,
        this.cells.gridHeight,
      );
      this.viewportDirty = false;
      this.forceFullRedraw = true;
    }

    const damage = this.forceFullRedraw
      ? { kind: "full" as const }
      : frame.damage;
    if (damage.kind !== "none")
      this.updateModel(frame, damage, this.profile, this.atlas, this.resources);
    const cursorChanged = this.rectangles.updateCursor(
      frame,
      this.cells,
      this.profile,
      this.gl,
      this.resources.cursorBuffer,
    );
    const blinkChanged =
      this.hasBlinkingCells &&
      this.lastTextBlinkVisible !== frame.textBlinkVisible;
    if (
      damage.kind === "none" &&
      !cursorChanged &&
      !blinkChanged &&
      !this.forcePresent
    )
      return false;
    drawWebGlFrame(
      this.gl,
      this.resources,
      this.profile,
      this.atlas,
      this.cells,
      this.rectangles,
      this.glyphInstanceCount,
      this.canvas.height - this.cells.gridHeight,
      frame.textBlinkVisible,
    );
    this.forcePresent = false;
    this.lastTextBlinkVisible = frame.textBlinkVisible;
    this.forceFullRedraw = false;
    this.frameCount += 1;
    return true;
  }

  requestPresentation(): void {
    this.forcePresent = true;
  }

  resetModel(): void {
    if (this.fallback) return;
    this.rectangles.forgetCursor();
    this.forceFullRedraw = true;
    this.cells.reset();
    this.glyphInstanceCount = 0;
  }

  diagnostics(): WebGlCellRendererStats {
    return {
      cells: this.cells.cols * this.cells.rows,
      cellCapacity: this.cells.capacity,
      backingStoreResizes: this.backingStoreResizeCount,
      glyphs: this.atlas?.glyphCount ?? 0,
      atlasBytes: this.atlas?.byteSize ?? 0,
      atlasUploads: this.atlas?.uploadCount ?? 0,
      atlasUploadedBytes: this.atlas?.uploadedBytes ?? 0,
      cpuBufferBytes:
        (this.atlas?.cpuByteSize ?? 0) +
        this.cells.byteSize +
        this.rectangles.byteSize,
      gpuBufferBytes:
        this.glyphGpuCapacity * GLYPH_FLOATS * 4 + this.rectangles.gpuBytes,
      canvasColorBytes: this.disposed
        ? 0
        : this.canvas.width * this.canvas.height * 4,
      frames: this.frameCount,
      uploads: this.uploadCount,
      uploadedGlyphBytes: this.uploadedGlyphBytes,
      uploadedRectangleBytes: this.rectangles.uploadedBytes,
      contextRecoveries: this.contextRecoveryCount,
    };
  }

  get hasBlinkingCells(): boolean {
    return this.cells.blinkingRowCount > 0;
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.clearContextRestoreTimer();
    this.canvas.removeEventListener("webglcontextlost", this.handleContextLost);
    this.canvas.removeEventListener(
      "webglcontextrestored",
      this.handleContextRestored,
    );
    this.canvas.remove();
    this.atlas?.dispose();
    this.atlas = null;
    this.deleteResources();
    this.context?.getExtension("WEBGL_lose_context")?.loseContext();
    this.canvas.width = 1;
    this.canvas.height = 1;
    this.cells.dispose();
    this.rectangles.dispose();
    this.glyphGpuCapacity = 0;
    this.onContextRestored = null;
    this.onContextFailure = null;
  }

  private readonly handleContextLost = (event: Event): void => {
    event.preventDefault();
    this.contextLost = true;
    this.clearContextRestoreTimer();
    this.contextRestoreTimer = window.setTimeout(() => {
      this.contextRestoreTimer = null;
      this.onContextFailure?.(
        new Error("WebGL context was not restored within 3 seconds"),
      );
    }, CONTEXT_RESTORE_TIMEOUT_MS);
  };

  private readonly handleContextRestored = (): void => {
    if (this.disposed) return;
    this.clearContextRestoreTimer();
    this.contextLost = false;
    this.atlas = null;
    this.glyphGpuCapacity = 0;
    this.resources = createRendererResources(this.gl);
    this.rectangles.contextRestored();
    if (this.profile) {
      this.atlas = new WebGlGlyphAtlas(
        this.gl,
        this.profile.metrics,
        this.profile.scale,
      );
    }
    this.contextRecoveryCount += 1;
    this.viewportDirty = true;
    this.forceFullRedraw = true;
    this.onContextRestored?.();
  };

  private updateModel(
    frame: WebGlRendererFrame,
    damage: TerminalDamage,
    profile: WebGlRendererProfile,
    atlas: WebGlGlyphAtlas,
    resources: RendererResources,
  ): void {
    const cells = frame.model.renderCells();
    const expected = this.cells.cols * this.cells.rows;
    if (cells.length !== expected) {
      throw new Error(
        `Ghostty viewport mismatch: expected ${expected}, received ${cells.length}`,
      );
    }

    let ranges =
      damage.kind === "rows"
        ? damage.ranges
        : [{ start: 0, end: this.cells.rows - 1 }];
    this.rectangles.setRows(this.cells.rows);
    let stable = false;
    let rectanglesChanged = damage.kind === "full";
    for (let attempt = 0; attempt < 3 && !stable; attempt += 1) {
      const generation = atlas.generation;
      for (const range of ranges) {
        rectanglesChanged =
          this.cells.buildRows(
            frame,
            cells,
            profile,
            atlas,
            this.rectangles.dirtyRows,
            range.start,
            range.end,
          ) || rectanglesChanged;
      }
      stable = generation === atlas.generation;
      if (!stable) ranges = [{ start: 0, end: this.cells.rows - 1 }];
    }
    if (!stable) throw new Error("Visible glyphs exceed the atlas budget");
    if (rectanglesChanged)
      this.rectangles.buildBackgrounds(
        damage.kind === "full",
        this.cells,
        profile,
        this.gl,
        resources.backgroundBuffer,
      );
    this.uploadGlyphs(ranges, resources);
  }

  private uploadGlyphs(
    ranges: readonly { readonly start: number; readonly end: number }[],
    resources: RendererResources,
  ): void {
    const gl = this.gl;
    gl.bindBuffer(gl.ARRAY_BUFFER, resources.glyphBuffer);
    const full =
      ranges.length === 1 &&
      ranges[0].start === 0 &&
      ranges[0].end === this.cells.rows - 1;
    if (full) {
      const active = this.cells.glyphAttributes.subarray(
        0,
        this.cells.cols * this.cells.rows * GLYPH_FLOATS,
      );
      this.ensureGlyphGpuCapacity();
      gl.bufferSubData(gl.ARRAY_BUFFER, 0, active);
      this.uploadCount += 1;
      this.uploadedGlyphBytes += active.byteLength;
    } else {
      for (const range of ranges) {
        const start = range.start * this.cells.cols * GLYPH_FLOATS;
        const end = (range.end + 1) * this.cells.cols * GLYPH_FLOATS;
        const bytes = this.cells.glyphAttributes.subarray(start, end);
        gl.bufferSubData(gl.ARRAY_BUFFER, start * 4, bytes);
        this.uploadCount += 1;
        this.uploadedGlyphBytes += bytes.byteLength;
      }
    }
    this.glyphInstanceCount = this.cells.cols * this.cells.rows;
  }

  private compactCells(): boolean {
    const { capacity } = this.cells;
    if (!this.cells.compact()) return false;
    if (this.cells.capacity !== capacity) this.ensureGlyphGpuCapacity(true);
    return true;
  }

  private ensureGlyphGpuCapacity(force = false): void {
    const resources = this.resources;
    if (
      !resources ||
      (!force && this.glyphGpuCapacity >= this.cells.capacity)
    ) {
      return;
    }
    this.gl.bindBuffer(this.gl.ARRAY_BUFFER, resources.glyphBuffer);
    this.gl.bufferData(
      this.gl.ARRAY_BUFFER,
      this.cells.capacity * GLYPH_FLOATS * 4,
      this.gl.DYNAMIC_DRAW,
    );
    this.glyphGpuCapacity = this.cells.capacity;
  }

  private deleteResources(): void {
    const resources = this.resources;
    this.resources = null;
    this.glyphGpuCapacity = 0;
    if (!resources || this.contextLost) return;
    deleteRendererResources(this.gl, resources);
  }

  private clearContextRestoreTimer(): void {
    if (this.contextRestoreTimer !== null) {
      window.clearTimeout(this.contextRestoreTimer);
    }
    this.contextRestoreTimer = null;
  }

  private assertLive(): void {
    if (this.disposed) throw new Error("WebGL renderer is disposed");
  }
}
