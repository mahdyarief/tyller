/**
 * Adapted from xterm.js's GlyphRenderer, RectangleRenderer, and WebglRenderer.
 * Copyright (c) 2018 The xterm.js authors. MIT licensed.
 */

import type { TerminalDamage } from "@/features/terminal/backend/contracts";
import { CanvasBackingStore, type GestureGrowth } from "../gpu/CanvasBackingStore";
import { DWRITE_GAMMA_RATIOS } from "../gpu/textContrast";
import { WebGlGlyphAtlas } from "./WebGlGlyphAtlas";
import {
  GLYPH_FLOATS, MAX_SURFACE_CELLS,
  type WebGlCellRendererStats, type WebGlRendererFrame, type WebGlRendererProfile,
  nextPowerOfTwo, nextWebGlCellCapacity, paintCanvasFrame, rendererProfileKey, resetGlyphGrid,
} from "./webGlRendererModel";
import {
  COLOR_FRAGMENT_SHADER, COLOR_VERTEX_SHADER, GLYPH_FRAGMENT_SHADER, GLYPH_VERTEX_SHADER,
  PROJECTION_MATRIX, type Program, type RendererResources, createRendererResources,
} from "./webGlShaders";
import {
  type WebGlSceneState, allocateWebGlSceneCells, buildWebGlBackgrounds, buildWebGlRows,
  createWebGlSceneState, releaseWebGlSceneArrays, resetWebGlSceneModel, updateWebGlCursor,
} from "./webGlSceneBuilder";

export {
  COLOR_FRAGMENT_SHADER, COLOR_VERTEX_SHADER, GLYPH_FRAGMENT_SHADER, GLYPH_VERTEX_SHADER,
  nextWebGlCellCapacity, rendererProfileKey, resetGlyphGrid,
};
export type { WebGlCellRendererStats, WebGlRendererFrame, WebGlRendererProfile };

const CONTEXT_RESTORE_TIMEOUT_MS = 3_000;

export class WebGlCellRenderer {
  readonly canvas = document.createElement("canvas");

  private readonly backingStore = new CanvasBackingStore(this.canvas);
  private readonly context: WebGL2RenderingContext | null;
  private readonly fallback: CanvasRenderingContext2D | null;
  private readonly scene: WebGlSceneState = createWebGlSceneState();

  private get gl(): WebGL2RenderingContext {
    if (!this.context) throw new Error("WebGL2 is not active");
    return this.context;
  }

  private resources: RendererResources | null = null;
  private profile: WebGlRendererProfile | null = null;
  private atlas: WebGlGlyphAtlas | null = null;
  private forcePresent = true;
  private lastTextBlinkVisible = true;
  private glyphInstanceCount = 0;
  private glyphGpuCapacity = 0;
  private cellCapacity = 0;
  private rowCapacity = 0;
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
    this.fallback = context ? null : this.canvas.getContext("2d", { alpha: false });
    if (!context) {
      if (!this.fallback) throw new Error("WebGL2 is unavailable in this webview and Canvas 2D failed");
      return;
    }
    this.resources = createRendererResources(this.gl);
    this.canvas.addEventListener("webglcontextlost", this.handleContextLost);
    this.canvas.addEventListener("webglcontextrestored", this.handleContextRestored);
  }

  configure(
    profile: WebGlRendererProfile,
    onContextRestored: () => void,
    onContextFailure: (error: Error) => void,
  ): void {
    this.assertLive();
    this.onContextRestored = onContextRestored;
    this.onContextFailure = onContextFailure;
    const fontChanged = !this.profile || rendererProfileKey(this.profile) !== rendererProfileKey(profile);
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

  resize(cols: number, rows: number, deferCompaction = false, gesture?: GestureGrowth): boolean {
    this.assertLive();
    if (!this.profile) throw new Error("WebGL renderer is not configured");
    if (cols * rows > MAX_SURFACE_CELLS) {
      throw new RangeError(`Terminal surface exceeds ${MAX_SURFACE_CELLS} visible cells`);
    }

    const changed = cols !== this.scene.cols || rows !== this.scene.rows;
    this.scene.cols = cols;
    this.scene.rows = rows;
    const width = Math.max(1, cols * this.profile.metrics.deviceCellWidth);
    const height = Math.max(1, rows * this.profile.metrics.deviceCellHeight);
    if (this.fallback) {
      const resized = this.canvas.width !== width || this.canvas.height !== height;
      if (resized) {
        this.canvas.width = width;
        this.canvas.height = height;
        this.backingStoreResizeCount++;
      }
      this.canvas.style.width = `${width / this.profile.scale}px`;
      this.canvas.style.height = `${height / this.profile.scale}px`;
      return changed || resized;
    }
    if (width !== this.scene.gridWidth || height !== this.scene.gridHeight) {
      this.scene.gridWidth = width;
      this.scene.gridHeight = height;
      this.viewportDirty = true;
    }
    const backingStoreChanged = this.backingStore.stage(width, height, this.profile.scale, gesture);
    if (backingStoreChanged) this.viewportDirty = true;
    if (changed) this.resizeModel(cols, rows);
    const capacityChanged = deferCompaction ? false : this.compactModelIfNeeded(cols * rows, rows);
    if (changed || backingStoreChanged || capacityChanged) this.forceFullRedraw = true;
    return changed || backingStoreChanged || capacityChanged;
  }

  render(frame: WebGlRendererFrame): boolean {
    this.assertLive();
    if (this.fallback && this.profile && this.scene.cols && this.scene.rows) {
      paintCanvasFrame(this.fallback, frame, this.profile);
      this.frameCount++;
      return true;
    }
    if (this.contextLost || !this.resources || !this.profile || !this.atlas || this.scene.cols < 1 || this.scene.rows < 1) {
      return false;
    }
    const backingStoreChanged = this.backingStore.commit();
    if (backingStoreChanged) this.backingStoreResizeCount += 1;
    if (backingStoreChanged || this.viewportDirty) {
      // The backing store can retain slack. Anchor the visible grid at its top-left.
      this.gl.viewport(0, this.canvas.height - this.scene.gridHeight, this.scene.gridWidth, this.scene.gridHeight);
      this.viewportDirty = false;
      this.forceFullRedraw = true;
    }

    const damage = this.forceFullRedraw ? { kind: "full" as const } : frame.damage;
    if (damage.kind !== "none") this.updateModel(frame, damage);
    const cursorChanged = updateWebGlCursor(this.scene, this.profile, frame, this.gl, this.resources?.cursorBuffer ?? null);
    const blinkChanged = this.hasBlinkingCells && this.lastTextBlinkVisible !== frame.textBlinkVisible;
    if (damage.kind === "none" && !cursorChanged && !blinkChanged && !this.forcePresent) return false;
    this.draw(frame.textBlinkVisible);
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
    this.forceFullRedraw = true;
    resetWebGlSceneModel(this.scene);
    this.glyphInstanceCount = 0;
  }

  diagnostics(): WebGlCellRendererStats {
    const s = this.scene;
    return {
      cells: s.cols * s.rows,
      cellCapacity: this.cellCapacity,
      backingStoreResizes: this.backingStoreResizeCount,
      glyphs: this.atlas?.glyphCount ?? 0,
      atlasBytes: this.atlas?.byteSize ?? 0,
      atlasUploads: this.atlas?.uploadCount ?? 0,
      atlasUploadedBytes: this.atlas?.uploadedBytes ?? 0,
      cpuBufferBytes:
        (this.atlas?.cpuByteSize ?? 0) +
        s.blinkingRows.byteLength + s.glyphAttributes.byteLength + s.backgrounds.byteLength +
        s.foregrounds.byteLength + s.underlineColors.byteLength + s.flags.byteLength +
        s.widths.byteLength + s.decorations.byteLength + s.backgroundVertices.attributes.byteLength +
        s.rectangleRows.byteLength + s.rectangleDirtyRows.byteLength + s.rectangleScratch.attributes.byteLength +
        s.cursorVertices.attributes.byteLength + s.uploadedCursor.byteLength,
      gpuBufferBytes: this.glyphGpuCapacity * GLYPH_FLOATS * 4 + s.backgroundGpuBytes,
      canvasColorBytes: this.disposed ? 0 : this.canvas.width * this.canvas.height * 4,
      frames: this.frameCount,
      uploads: this.uploadCount,
      uploadedGlyphBytes: this.uploadedGlyphBytes,
      uploadedRectangleBytes: s.uploadedRectangleBytes,
      contextRecoveries: this.contextRecoveryCount,
    };
  }

  get hasBlinkingCells(): boolean {
    return this.scene.blinkingRowCount > 0;
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.clearContextRestoreTimer();
    this.canvas.removeEventListener("webglcontextlost", this.handleContextLost);
    this.canvas.removeEventListener("webglcontextrestored", this.handleContextRestored);
    this.canvas.remove();
    this.atlas?.dispose();
    this.atlas = null;
    this.deleteResources();
    this.context?.getExtension("WEBGL_lose_context")?.loseContext();
    this.canvas.width = 1;
    this.canvas.height = 1;
    releaseWebGlSceneArrays(this.scene);
    this.glyphGpuCapacity = 0;
    this.cellCapacity = 0;
    this.onContextRestored = null;
    this.onContextFailure = null;
  }

  private readonly handleContextLost = (event: Event): void => {
    event.preventDefault();
    this.contextLost = true;
    this.clearContextRestoreTimer();
    this.contextRestoreTimer = window.setTimeout(() => {
      this.contextRestoreTimer = null;
      this.onContextFailure?.(new Error("WebGL context was not restored within 3 seconds"));
    }, CONTEXT_RESTORE_TIMEOUT_MS);
  };

  private readonly handleContextRestored = (): void => {
    if (this.disposed) return;
    this.clearContextRestoreTimer();
    this.contextLost = false;
    this.atlas = null;
    this.glyphGpuCapacity = 0;
    this.scene.backgroundGpuBytes = 0;
    this.resources = createRendererResources(this.gl);
    this.scene.uploadedCursorCount = -1;
    if (this.profile) {
      this.atlas = new WebGlGlyphAtlas(this.gl, this.profile.metrics, this.profile.scale);
    }
    this.contextRecoveryCount += 1;
    this.viewportDirty = true;
    this.forceFullRedraw = true;
    this.onContextRestored?.();
  };

  private updateModel(frame: WebGlRendererFrame, damage: TerminalDamage): void {
    const cells = frame.model.renderCells();
    const expected = this.scene.cols * this.scene.rows;
    if (cells.length !== expected) {
      throw new Error(`Ghostty viewport mismatch: expected ${expected}, received ${cells.length}`);
    }

    let ranges = damage.kind === "rows" ? damage.ranges : [{ start: 0, end: this.scene.rows - 1 }];
    if (this.scene.rectangleDirtyRows.length !== this.scene.rows) {
      this.scene.rectangleDirtyRows = new Uint8Array(this.scene.rows);
      this.scene.rectangleRows = new Uint32Array(this.scene.rows + 1);
    }
    let stable = false;
    let rectanglesChanged = damage.kind === "full";
    for (let attempt = 0; attempt < 3 && !stable; attempt += 1) {
      const generation = this.atlas?.generation ?? 0;
      for (const range of ranges) {
        if (this.profile && this.atlas) {
          rectanglesChanged =
            buildWebGlRows(this.scene, this.profile, this.atlas, frame, cells, range.start, range.end) ||
            rectanglesChanged;
        }
      }
      stable = generation === this.atlas?.generation;
      if (!stable) ranges = [{ start: 0, end: this.scene.rows - 1 }];
    }
    if (!stable) throw new Error("Visible glyphs exceed the atlas budget");
    if (rectanglesChanged && this.profile) {
      buildWebGlBackgrounds(this.scene, this.profile, this.gl, this.resources?.backgroundBuffer ?? null, damage.kind === "full");
    }
    this.uploadGlyphs(ranges);
  }

  private uploadGlyphs(ranges: readonly { readonly start: number; readonly end: number }[]): void {
    const resources = this.resources;
    if (!resources) return;
    const gl = this.gl;
    gl.bindBuffer(gl.ARRAY_BUFFER, resources.glyphBuffer);
    const full = ranges.length === 1 && ranges[0].start === 0 && ranges[0].end === this.scene.rows - 1;
    if (full) {
      const active = this.scene.glyphAttributes.subarray(0, this.scene.cols * this.scene.rows * GLYPH_FLOATS);
      this.ensureGlyphGpuCapacity();
      gl.bufferSubData(gl.ARRAY_BUFFER, 0, active);
      this.uploadCount += 1;
      this.uploadedGlyphBytes += active.byteLength;
    } else {
      for (const range of ranges) {
        const start = range.start * this.scene.cols * GLYPH_FLOATS;
        const end = (range.end + 1) * this.scene.cols * GLYPH_FLOATS;
        const bytes = this.scene.glyphAttributes.subarray(start, end);
        gl.bufferSubData(gl.ARRAY_BUFFER, start * 4, bytes);
        this.uploadCount += 1;
        this.uploadedGlyphBytes += bytes.byteLength;
      }
    }
    this.glyphInstanceCount = this.scene.cols * this.scene.rows;
  }

  private draw(textBlinkVisible: boolean): void {
    const resources = this.resources;
    const profile = this.profile;
    const atlas = this.atlas;
    if (!resources || !profile || !atlas) return;
    const gl = this.gl;
    const background = profile.theme.background;
    gl.disable(gl.DEPTH_TEST);
    gl.disable(gl.STENCIL_TEST);
    gl.clearColor(background[0] / 255, background[1] / 255, background[2] / 255, 1);
    gl.clear(gl.COLOR_BUFFER_BIT);

    gl.disable(gl.BLEND);
    this.drawRectangles(resources.colorProgram, resources.backgroundVao, this.scene.backgroundVertices.count);
    this.drawRectangles(resources.colorProgram, resources.cursorVao, this.scene.cursorVertices.count);

    gl.enable(gl.BLEND);
    gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);
    gl.useProgram(resources.glyphProgram.value);
    gl.bindVertexArray(resources.glyphVao);
    gl.uniformMatrix4fv(resources.glyphProgram.projection, false, PROJECTION_MATRIX);
    gl.uniform2f(resources.glyphProgram.resolution, this.scene.gridWidth, this.scene.gridHeight);
    atlas.bindAndUpload();
    gl.uniform1i(resources.glyphProgram.atlas, 0);
    gl.uniform1i(resources.glyphProgram.colorAtlas, 1);
    gl.uniform1i(resources.glyphProgram.textBlinkVisible, textBlinkVisible ? 1 : 0);
    gl.uniform4f(resources.glyphProgram.cursor, this.scene.blockColumn, this.scene.blockRow, this.scene.blockCount, this.scene.blockCount > 0 ? 1 : 0);
    const text = profile.theme.cursorText;
    gl.uniform3f(resources.glyphProgram.cursorText, text[0] / 255, text[1] / 255, text[2] / 255);
    const { deviceCellWidth: cellWidth, deviceCellHeight: cellHeight } = profile.metrics;
    // gl_FragCoord includes the viewport's bottom offset, while the box uses
    // top-down coordinates after the shader flips Y against the grid height.
    const viewportBottom = this.canvas.height - this.scene.gridHeight;
    gl.uniform4f(
      resources.glyphProgram.cursorBox,
      this.scene.blockColumn * cellWidth,
      this.scene.blockRow * cellHeight - viewportBottom,
      (this.scene.blockColumn + this.scene.blockCount) * cellWidth,
      (this.scene.blockRow + 1) * cellHeight - viewportBottom,
    );
    gl.uniform2f(resources.glyphProgram.cells, this.scene.cols, this.scene.rows);
    gl.uniform2f(resources.glyphProgram.contrast, profile.contrast.enhancedContrast, profile.contrast.alphaCorrection);
    gl.uniform4fv(resources.glyphProgram.gamma, DWRITE_GAMMA_RATIOS);
    gl.drawElementsInstanced(gl.TRIANGLE_STRIP, 4, gl.UNSIGNED_BYTE, 0, this.glyphInstanceCount);
  }

  private drawRectangles(program: Program, vao: WebGLVertexArrayObject, count: number): void {
    if (count === 0) return;
    const gl = this.gl;
    gl.useProgram(program.value);
    gl.bindVertexArray(vao);
    gl.uniformMatrix4fv(program.projection, false, PROJECTION_MATRIX);
    gl.drawElementsInstanced(gl.TRIANGLE_STRIP, 4, gl.UNSIGNED_BYTE, 0, count);
  }

  private resizeModel(cols: number, rows: number): void {
    const cells = cols * rows;
    if (cells > this.cellCapacity) {
      this.cellCapacity = nextWebGlCellCapacity(this.cellCapacity, cells);
      allocateWebGlSceneCells(this.scene, this.cellCapacity);
      this.ensureGlyphGpuCapacity();
    }
    if (rows > this.rowCapacity) {
      this.rowCapacity = nextPowerOfTwo(rows);
      this.scene.blinkingRows = new Uint8Array(this.rowCapacity);
    } else {
      this.scene.blinkingRows.fill(0, 0, rows);
    }
    this.scene.blinkingRowCount = 0;
    resetGlyphGrid(this.scene.glyphAttributes, cols, rows);
  }

  private compactModelIfNeeded(cells: number, rows: number): boolean {
    const targetCells = nextWebGlCellCapacity(0, cells);
    const compactCells = this.cellCapacity >= targetCells * 2 && this.cellCapacity - targetCells >= 4_096;
    const targetRows = nextPowerOfTwo(rows);
    const compactRows = this.rowCapacity >= targetRows * 2;
    if (!compactCells && !compactRows) return false;
    if (compactCells) {
      this.cellCapacity = targetCells;
      allocateWebGlSceneCells(this.scene, this.cellCapacity);
      this.ensureGlyphGpuCapacity(true);
    }
    if (compactRows) {
      this.rowCapacity = targetRows;
      this.scene.blinkingRows = new Uint8Array(this.rowCapacity);
    }
    this.scene.blinkingRowCount = 0;
    resetGlyphGrid(this.scene.glyphAttributes, this.scene.cols, this.scene.rows);
    return true;
  }

  private ensureGlyphGpuCapacity(force = false): void {
    const resources = this.resources;
    if (!resources || (!force && this.glyphGpuCapacity >= this.cellCapacity)) return;
    this.gl.bindBuffer(this.gl.ARRAY_BUFFER, resources.glyphBuffer);
    this.gl.bufferData(this.gl.ARRAY_BUFFER, this.cellCapacity * GLYPH_FLOATS * 4, this.gl.DYNAMIC_DRAW);
    this.glyphGpuCapacity = this.cellCapacity;
  }

  private deleteResources(): void {
    const resources = this.resources;
    this.resources = null;
    this.glyphGpuCapacity = 0;
    if (!resources || this.contextLost) return;
    for (const vao of resources.vaos) this.gl.deleteVertexArray(vao);
    for (const buffer of resources.buffers) this.gl.deleteBuffer(buffer);
    for (const program of resources.programs) this.gl.deleteProgram(program);
  }

  private clearContextRestoreTimer(): void {
    if (this.contextRestoreTimer !== null) window.clearTimeout(this.contextRestoreTimer);
    this.contextRestoreTimer = null;
  }

  private assertLive(): void {
    if (this.disposed) throw new Error("WebGL renderer is disposed");
  }
}
