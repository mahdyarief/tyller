import { smoothHooks } from "@/core/smoothHooks";
import type { GhosttyGpuFrame, GhosttyTerminalModelApi } from "../GhosttyTerminalModel";
import type { GhosttySearchController } from "../search/GhosttySearchController";
import type { TerminalSelectionController } from "../selection/TerminalSelectionController";
import { TerminalGlyphMap, type RasterBudget } from "./GlyphMap";
import { type DeviceRect, deviceRectsEqual } from "./PaneRects";
import { ScreenUniform, type ScreenUniformState } from "./ScreenUniform";
import { SCREEN_UNIFORM_BYTES } from "./shaders";
import {
  cursorRect,
  decorationMetrics,
  leftOverhangPadding,
  NO_SELECTION,
  selectionUniform,
} from "./terminalGeometry";
import type { TerminalFontMetrics, TerminalGpuTheme } from "./terminalVisuals";
import type { TextContrast } from "./textContrast";
import {
  CELL_RECORD_BYTES,
  compactWebGpuCellCapacity,
  nextWebGpuCellCapacity,
  packSearchMask,
} from "./WebGpuCellBuffer";
import type { WebGpuSharedResources } from "./WebGpuSharedResources";
import { FIRST_FRAME_RASTER_BUDGET_MS, type GlyphAtlasLease } from "./WebGpuTerminalRuntime";
import { computeGridShift, GLYPH_HOLD_MS } from "./webGpuSurfaceDom";
import type { WebGpuSurfaceBlink } from "./webGpuSurfaceBlink";

export class WebGpuSurfaceBuffers {
  atlasLease: GlyphAtlasLease | null = null;
  glyphMap = new TerminalGlyphMap();
  heldRows: { start: number; end: number; until: number } | null = null;
  uniformBuffer: GPUBuffer | null = null;
  cellsBuffer: GPUBuffer | null = null;
  glyphMapBuffer: GPUBuffer | null = null;
  searchBuffer: GPUBuffer | null = null;
  bindGroup: GPUBindGroup | null = null;
  bindGroupDirty = true;
  readonly screen = new ScreenUniform();
  searchScratch = new Uint8Array(0);
  searchRevision = -1;
  forcePresent = true;
  needsResync = true;
  forceFullRedraw = true;
  runtimeGeneration = 0;
  cellCapacity = 0;
  cellCompactionCount = 0;
  uploadCount = 0;
  uploadedBytes = 0;
  boundAtlasGeneration = 0;
  hasFrame = false;
  drawCells = 0;
  lastScreenState: ScreenUniformState | null = null;

  get isReady(): boolean {
    return this.cellsBuffer !== null && this.uniformBuffer !== null && this.atlasLease !== null;
  }

  get retainedBufferBytes(): number {
    return (
      (this.cellsBuffer?.size ?? 0) +
      (this.uniformBuffer?.size ?? 0) +
      (this.glyphMapBuffer?.size ?? 0) +
      (this.searchBuffer?.size ?? 0)
    );
  }

  get cpuBufferBytes(): number {
    return this.screen.data.byteLength + this.glyphMap.byteSize + this.searchScratch.byteLength;
  }

  get atlasBindingStale(): boolean {
    const lease = this.atlasLease;
    return lease !== null && lease.atlas.generation !== this.boundAtlasGeneration;
  }

  initialize(
    resources: WebGpuSharedResources,
    atlasLease: GlyphAtlasLease,
    initialCells: number,
  ): void {
    this.atlasLease = atlasLease;
    this.glyphMap = new TerminalGlyphMap();
    this.heldRows = null;
    this.needsResync = true;
    this.forceFullRedraw = true;
    this.screen.invalidate();
    this.uniformBuffer = resources.device.createBuffer({
      label: "Tyller terminal surface uniform",
      size: SCREEN_UNIFORM_BYTES,
      usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST,
    });
    this.glyphMapBuffer = this.createGlyphMapBuffer(resources.device, this.glyphMap.capacity);
    this.ensureCellCapacity(initialCells, resources.device, false, false);
    this.bindGroupDirty = true;
    this.runtimeGeneration = resources.generation;
  }

  release(): void {
    this.cellsBuffer?.destroy();
    this.uniformBuffer?.destroy();
    this.glyphMapBuffer?.destroy();
    this.searchBuffer?.destroy();
    this.cellsBuffer = null;
    this.uniformBuffer = null;
    this.glyphMapBuffer = null;
    this.searchBuffer = null;
    this.bindGroup = null;
    this.bindGroupDirty = true;
    this.searchRevision = -1;
    this.searchScratch = new Uint8Array(0);
    this.atlasLease?.release();
    this.atlasLease = null;
    this.glyphMap = new TerminalGlyphMap();
    this.hasFrame = false;
    this.lastScreenState = null;
    this.cellCapacity = 0;
    this.forceFullRedraw = true;
    this.needsResync = true;
  }

  rebindAtlas(resources: WebGpuSharedResources): void {
    if (this.bindGroupDirty || this.bindGroup === null || !this.atlasBindingStale) return;
    this.updateBindGroup(resources);
  }

  encode(pass: GPURenderPassEncoder, resources: WebGpuSharedResources): void {
    if (!this.bindGroup) return;
    pass.setBindGroup(0, this.bindGroup);
    pass.setPipeline(resources.backgroundPipeline);
    pass.draw(3);
    pass.setPipeline(resources.glyphPipeline);
    pass.draw(6, this.drawCells);
  }

  /**
   * While presentation is held the cells, glyph map and grid of the last frame stay as they
   * are, but the window canvas may still have moved or resized the pane's rectangle, and the
   * shader maps the grid onto that rectangle. Repacks the uniform for it.
   */
  refreshHeldViewport(device: GPUDevice, rect: DeviceRect | undefined): boolean {
    const state = this.lastScreenState;
    if (!state || !rect || !this.uniformBuffer) return false;
    if (deviceRectsEqual(state.viewport, rect)) return false;
    // The held frame is the grid of the previous size: keep its shift (the cursor row stays on
    // screen, as during the gesture) but never past what the new rectangle leaves out.
    const deficit = Math.max(0, state.rows * state.cellHeight - rect.height);
    const shiftY = Math.min(state.shiftY, deficit);
    this.packAndUpload({ ...state, viewport: rect, shiftY }, device);
    return this.hasFrame;
  }

  /** A replacement needs every row uploaded in the same frame. */
  ensureCellCapacity(
    cellCount: number,
    device: GPUDevice,
    compact: boolean,
    resizeInteractionActive: boolean,
  ): boolean {
    if (cellCount <= this.cellCapacity && this.cellsBuffer) {
      if (!compact || resizeInteractionActive) return false;
      const capacity = compactWebGpuCellCapacity(this.cellCapacity, cellCount);
      if (capacity === null) return false;
      this.replaceCellBuffer(capacity, device);
      this.cellCompactionCount += 1;
    } else {
      const capacity = nextWebGpuCellCapacity(this.cellCapacity, cellCount);
      this.replaceCellBuffer(capacity, device);
    }
    return true;
  }

  replaceCellBuffer(capacity: number, device: GPUDevice): void {
    this.cellsBuffer?.destroy();
    this.cellCapacity = capacity;
    this.cellsBuffer = device.createBuffer({
      label: "Tyller terminal cell records",
      size: capacity * CELL_RECORD_BYTES,
      usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST,
    });
    this.bindGroupDirty = true;
  }

  createGlyphMapBuffer(device: GPUDevice, entries: number): GPUBuffer {
    return device.createBuffer({
      label: "Tyller terminal glyph map",
      size: entries * 4,
      usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST,
    });
  }

  uploadCells(frame: GhosttyGpuFrame, everything: boolean, device: GPUDevice): boolean {
    const buffer = this.cellsBuffer;
    if (!buffer) return false;
    const rowBytes = frame.cols * CELL_RECORD_BYTES;
    const held = this.heldRows;
    this.heldRows = null;
    const ranges = everything
      ? [{ start: 0, end: frame.rows - 1 }]
      : held && held.start <= held.end
        ? [held]
        : frame.dirtyRanges;
    for (const range of ranges) {
      const offset = range.start * rowBytes;
      const length = (range.end - range.start + 1) * rowBytes;
      device.queue.writeBuffer(buffer, offset, frame.cells, offset, length);
      this.uploadCount += 1;
      this.uploadedBytes += length;
    }
    return ranges.length > 0;
  }

  /** Keep the previous GPU buffers intact until a burst is ready, even if a neighbour redraws. */
  prepareGlyphs(
    frame: GhosttyGpuFrame,
    atlasStale: boolean,
    resync: boolean,
    budget: RasterBudget,
    schedule: () => void,
  ): boolean {
    const lease = this.atlasLease;
    if (!lease) return false;
    const atlas = lease.atlas;
    const map = this.glyphMap;
    map.ensureCapacity(frame.glyphCount);
    if (frame.epoch !== map.zigEpoch) {
      map.resetForEpoch(frame.epoch);
      map.adoptAtlasEpoch(atlas.epoch);
    } else if (atlasStale) {
      map.invalidateAtlas(atlas.epoch);
    }
    map.add(frame.newGlyphs);
    if (map.recovering) {
      map.scanCells(frame.cells, frame.cols, resync ? [{ start: 0, end: frame.rows - 1 }] : frame.dirtyRanges);
    }

    map.shedBacklog(frame.cells, frame.cols, frame.rows);
    const { full } = map.process(atlas, budget, resync ? FIRST_FRAME_RASTER_BUDGET_MS : undefined);
    atlas.commit();
    if (full) lease.requestFlush();
    else if (map.pending) schedule();

    // Old indices no longer address the same glyphs after an atlas flush.
    if (atlasStale && this.hasFrame) {
      this.heldRows = null;
      return false;
    }
    const pending = !full && map.pending > 0;
    if (pending) {
      this.heldRows ??= { start: frame.rows, end: -1, until: performance.now() + GLYPH_HOLD_MS };
    }
    const held = this.heldRows;
    if (!held) return false;
    // A resize replaces the grid. Never retain the borrowed cell view across frames.
    if (frame.fullDamage) {
      held.start = 0;
      held.end = frame.rows - 1;
    } else {
      for (const range of frame.dirtyRanges) {
        held.start = Math.min(held.start, range.start);
        held.end = Math.max(held.end, range.end);
      }
    }
    return pending && performance.now() < held.until;
  }

  uploadGlyphs(device: GPUDevice): boolean {
    const map = this.glyphMap;
    if (this.glyphMapBuffer?.size !== map.capacity * 4) {
      this.glyphMapBuffer?.destroy();
      this.glyphMapBuffer = this.createGlyphMapBuffer(device, map.capacity);
      map.markAllDirty();
      this.bindGroupDirty = true;
    }
    const dirty = map.takeDirty();
    if (dirty && this.glyphMapBuffer) {
      const count = Math.min(dirty.end, map.capacity - 1) - dirty.start + 1;
      device.queue.writeBuffer(this.glyphMapBuffer, dirty.start * 4, map.entries, dirty.start, count);
      this.uploadCount += 1;
      this.uploadedBytes += count * 4;
    }
    return dirty !== null;
  }

  /** Uploads the highlight mask only when it changes; frees it when empty. */
  updateSearchMask(search: GhosttySearchController, device: GPUDevice): boolean {
    const revision = search.maskRevision;
    if (revision === this.searchRevision) return false;
    this.searchRevision = revision;
    const mask = search.viewportMaskBytes();
    if (!mask) {
      if (!this.searchBuffer) return false;
      this.searchBuffer.destroy();
      this.searchBuffer = null;
      this.searchScratch = new Uint8Array(0);
      this.bindGroupDirty = true;
      return true;
    }
    const packed = packSearchMask(mask, this.searchScratch);
    if (packed.buffer !== this.searchScratch.buffer) {
      this.searchScratch = new Uint8Array(packed.buffer as ArrayBuffer);
    }
    if (!this.searchBuffer || this.searchBuffer.size !== packed.byteLength) {
      this.searchBuffer?.destroy();
      this.searchBuffer = device.createBuffer({
        label: "Tyller terminal search mask",
        size: packed.byteLength,
        usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST,
      });
      this.bindGroupDirty = true;
    }
    device.queue.writeBuffer(this.searchBuffer, 0, packed);
    this.uploadCount += 1;
    this.uploadedBytes += packed.byteLength;
    return true;
  }

  updateBindGroup(resources: WebGpuSharedResources): boolean {
    const lease = this.atlasLease;
    if (!lease || !this.uniformBuffer || !this.cellsBuffer || !this.glyphMapBuffer) return false;
    const atlas = lease.atlas;
    if (!this.bindGroupDirty && this.bindGroup && atlas.generation === this.boundAtlasGeneration) return false;
    this.bindGroup = resources.device.createBindGroup({
      label: "Tyller terminal surface bindings",
      layout: resources.bindGroupLayout,
      entries: [
        { binding: 0, resource: { buffer: this.uniformBuffer } },
        { binding: 1, resource: { buffer: this.cellsBuffer } },
        { binding: 2, resource: { buffer: this.glyphMapBuffer } },
        { binding: 3, resource: { buffer: atlas.tableBuffer } },
        { binding: 4, resource: { buffer: this.searchBuffer ?? resources.emptyStorage } },
        { binding: 5, resource: atlas.coverageTextureView },
        { binding: 6, resource: atlas.colorTextureView },
      ],
    });
    this.boundAtlasGeneration = atlas.generation;
    this.bindGroupDirty = false;
    return true;
  }

  updateScreenUniform(
    frame: GhosttyGpuFrame,
    cursor: ReturnType<GhosttyTerminalModelApi["cursor"]>,
    viewportOriginLine: number,
    device: GPUDevice,
    blink: WebGpuSurfaceBlink,
    selection: TerminalSelectionController,
    theme: TerminalGpuTheme,
    metrics: TerminalFontMetrics,
    contrast: TextContrast,
    rect: DeviceRect | undefined,
    waitingForGesture: boolean,
    benchId: number,
  ): boolean {
    if (!this.uniformBuffer) return false;
    blink.nativeCursorVisible =
      cursor.visible && cursor.x >= 0 && cursor.x < frame.cols && cursor.y >= 0 && cursor.y < frame.rows;
    if (cursor.blinking !== blink.cursorBlinking) {
      blink.cursorBlinking = cursor.blinking;
      blink.cursorVisible = true;
    }
    blink.armCursorBlink();
    const showCursor = blink.cursorEnabled && blink.cursorVisible && blink.nativeCursorVisible;
    const bounds = selection.normalizedBounds();
    const state: ScreenUniformState = {
      cols: frame.cols,
      rows: frame.rows,
      cellWidth: metrics.deviceCellWidth,
      cellHeight: metrics.deviceCellHeight,
      viewport: rect ?? {
        x: 0,
        y: 0,
        width: frame.cols * metrics.deviceCellWidth,
        height: frame.rows * metrics.deviceCellHeight,
      },
      shiftY: 0,
      textBlinkVisible: blink.textBlinkVisible,
      searchActive: this.searchBuffer !== null,
      cursor: showCursor ? cursorRect(cursor, cursor.style, metrics) : null,
      cursorColor: theme.cursor,
      cursorBlock: cursor.style === "block",
      cursorText: theme.cursorText,
      background: theme.background,
      selection: bounds ? selectionUniform(bounds, viewportOriginLine, frame.rows) : NO_SELECTION,
      selectionColor: theme.selection.color,
      selectionAlpha: theme.selection.alpha,
      decoration: decorationMetrics(metrics),
      leftOverhangPadding: leftOverhangPadding(metrics.font.letterSpacing, metrics.scale),
      contrast,
    };
    const shiftY = computeGridShift(state, cursor, waitingForGesture);
    if (__TYLLER_BENCH__ && blink.nativeCursorVisible) {
      // The cursor the application asked for, whatever phase its blink is in.
      const rect = cursorRect(cursor, cursor.style, metrics);
      const bottom = rect.y + rect.height - shiftY;
      smoothHooks()?.cursor(benchId, bottom > 0 && bottom <= state.viewport.height + 1);
    }
    return this.packAndUpload({ ...state, shiftY }, device);
  }

  /** Packs the uniform and uploads it when it differs from what the GPU holds. */
  packAndUpload(state: ScreenUniformState, device: GPUDevice): boolean {
    const buffer = this.uniformBuffer;
    if (!buffer) return false;
    this.lastScreenState = state;
    this.screen.pack(state);
    if (!this.screen.changed()) return false;
    device.queue.writeBuffer(buffer, 0, this.screen.data);
    this.screen.markUploaded();
    this.uploadCount += 1;
    this.uploadedBytes += SCREEN_UNIFORM_BYTES;
    return true;
  }
}
