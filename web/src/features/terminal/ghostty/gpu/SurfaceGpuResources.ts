import type { GhosttyGpuFrame } from "../ghosttyTerminalModel";
import type { GhosttySearchController } from "../search/GhosttySearchController";
import { ScreenUniform, type ScreenUniformState } from "./ScreenUniform";
import { SCREEN_UNIFORM_BYTES } from "./shaders";
import type { SurfaceState } from "./SurfaceState";
import { type RasterBudget, TerminalGlyphMap } from "./TerminalGlyphMap";
import type { WebGpuSharedResources } from "./WebGpuSharedResources";
import {
  CELL_RECORD_BYTES,
  compactWebGpuCellCapacity,
  nextWebGpuCellCapacity,
  packSearchMask,
} from "./webGpuCellBuffer";
import {
  FIRST_FRAME_RASTER_BUDGET_MS,
  type GlyphAtlasLease,
} from "./webGpuRuntimeTypes";
import { GLYPH_HOLD_MS } from "./webGpuSurfaceDom";

/** Everything one pane keeps on the GPU: its buffers, bind group and share of the glyph atlas. */
export class SurfaceGpuResources {
  readonly #state: SurfaceState;
  readonly #schedule: () => void;
  readonly #screen = new ScreenUniform();
  #atlasLease: GlyphAtlasLease | null = null;
  #glyphMap = new TerminalGlyphMap();
  #heldRows: { start: number; end: number; until: number } | null = null;
  #uniformBuffer: GPUBuffer | null = null;
  #cellsBuffer: GPUBuffer | null = null;
  #glyphMapBuffer: GPUBuffer | null = null;
  #searchBuffer: GPUBuffer | null = null;
  #bindGroup: GPUBindGroup | null = null;
  #bindGroupDirty = true;
  #boundAtlasGeneration = 0;
  #searchScratch = new Uint8Array(0);
  #searchRevision = -1;
  #cellCapacity = 0;
  #compactCells = false;
  #cellCompactionCount = 0;
  #uploadCount = 0;
  #uploadedBytes = 0;

  constructor(state: SurfaceState, schedule: () => void) {
    this.#state = state;
    this.#schedule = schedule;
  }

  get initialized(): boolean {
    return this.#uniformBuffer !== null;
  }

  /** A frame can be uploaded. */
  get ready(): boolean {
    return (
      this.#cellsBuffer !== null &&
      this.#uniformBuffer !== null &&
      this.#atlasLease !== null
    );
  }

  get bindGroup(): GPUBindGroup | null {
    return this.#bindGroup;
  }

  get searchActive(): boolean {
    return this.#searchBuffer !== null;
  }

  /** An atlas flush made every glyph index this pane uploaded name another glyph. */
  get atlasStale(): boolean {
    return this.#atlasLease?.atlas.epoch !== this.#glyphMap.atlasEpoch;
  }

  /** The bind group names only live resources. */
  get bound(): boolean {
    return (
      // A replaced buffer leaves the old bind group naming a destroyed one until the next
      // prepared frame rebinds it; so does an atlas another pane grew (see `rebindAtlas`).
      !this.#bindGroupDirty &&
      this.#bindGroup !== null &&
      !this.#atlasBindingStale()
    );
  }

  /** Creates the buffers. The caller releases everything when this throws. */
  initialize(
    lease: GlyphAtlasLease,
    cellCount: number,
    device: GPUDevice,
  ): void {
    this.#atlasLease = lease;
    this.#glyphMap = new TerminalGlyphMap();
    this.#heldRows = null;
    this.#screen.invalidate();
    this.#uniformBuffer = device.createBuffer({
      label: "Tyller terminal surface uniform",
      size: SCREEN_UNIFORM_BYTES,
      usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST,
    });
    this.#glyphMapBuffer = this.#createGlyphMapBuffer(
      device,
      this.#glyphMap.capacity,
    );
    this.ensureCellCapacity(cellCount, device);
    this.#bindGroupDirty = true;
  }

  release(): void {
    this.#cellsBuffer?.destroy();
    this.#uniformBuffer?.destroy();
    this.#glyphMapBuffer?.destroy();
    this.#searchBuffer?.destroy();
    this.#cellsBuffer = null;
    this.#uniformBuffer = null;
    this.#glyphMapBuffer = null;
    this.#searchBuffer = null;
    this.#bindGroup = null;
    this.#bindGroupDirty = true;
    this.#searchRevision = -1;
    this.#searchScratch = new Uint8Array(0);
    this.#atlasLease?.release();
    this.#atlasLease = null;
    this.#glyphMap = new TerminalGlyphMap();
    this.#cellCapacity = 0;
  }

  /** The next frame may move the cells into a smaller buffer. */
  requestCompaction(): void {
    this.#compactCells = true;
  }

  /**
   * The shared atlas replaced a texture or its glyph table since this pane's bind group was
   * made. Another pane grows the atlas while this one may not prepare at all in that frame,
   * and the old resources are destroyed once the frame completes. Rebinding needs no upload:
   * the new table holds every glyph written so far. A pane whose own buffers are being
   * replaced rebinds in its next prepared frame.
   */
  rebindAtlas(resources: WebGpuSharedResources): void {
    if (
      this.#bindGroupDirty ||
      this.#bindGroup === null ||
      !this.#atlasBindingStale()
    )
      return;
    this.updateBindGroup(resources);
  }

  #atlasBindingStale(): boolean {
    const lease = this.#atlasLease;
    return (
      lease !== null && lease.atlas.generation !== this.#boundAtlasGeneration
    );
  }

  /** A replacement needs every row uploaded in the same frame. */
  ensureCellCapacity(cellCount: number, device: GPUDevice): boolean {
    const compact = this.#compactCells;
    this.#compactCells = false;
    if (cellCount <= this.#cellCapacity && this.#cellsBuffer) {
      if (!compact || this.#state.resizeInteractionActive) return false;
      const capacity = compactWebGpuCellCapacity(this.#cellCapacity, cellCount);
      if (capacity === null) return false;
      this.#replaceCellBuffer(capacity, device);
      this.#cellCompactionCount += 1;
    } else {
      const capacity = nextWebGpuCellCapacity(this.#cellCapacity, cellCount);
      this.#replaceCellBuffer(capacity, device);
    }
    return true;
  }

  #replaceCellBuffer(capacity: number, device: GPUDevice): void {
    this.#cellsBuffer?.destroy();
    this.#cellCapacity = capacity;
    this.#cellsBuffer = device.createBuffer({
      label: "Tyller terminal cell records",
      size: capacity * CELL_RECORD_BYTES,
      usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST,
    });
    this.#bindGroupDirty = true;
  }

  #createGlyphMapBuffer(device: GPUDevice, entries: number): GPUBuffer {
    return device.createBuffer({
      label: "Tyller terminal glyph map",
      size: entries * 4,
      usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST,
    });
  }

  uploadCells(
    frame: GhosttyGpuFrame,
    everything: boolean,
    device: GPUDevice,
  ): boolean {
    const buffer = this.#cellsBuffer;
    if (!buffer) return false;
    const rowBytes = frame.cols * CELL_RECORD_BYTES;
    const held = this.#heldRows;
    this.#heldRows = null;
    const ranges = everything
      ? [{ start: 0, end: frame.rows - 1 }]
      : held && held.start <= held.end
        ? [held]
        : frame.dirtyRanges;
    for (const range of ranges) {
      const offset = range.start * rowBytes;
      const length = (range.end - range.start + 1) * rowBytes;
      device.queue.writeBuffer(buffer, offset, frame.cells, offset, length);
      this.#uploadCount += 1;
      this.#uploadedBytes += length;
    }
    return ranges.length > 0;
  }

  /** Keep the previous GPU buffers intact until a burst is ready, even if a neighbour redraws. */
  prepareGlyphs(
    frame: GhosttyGpuFrame,
    atlasStale: boolean,
    resync: boolean,
    budget: RasterBudget,
    hasFrame: boolean,
  ): boolean {
    const lease = this.#atlasLease;
    if (!lease) return false;
    const atlas = lease.atlas;
    const map = this.#glyphMap;
    map.ensureCapacity(frame.glyphCount);
    if (frame.epoch !== map.zigEpoch) {
      map.resetForEpoch(frame.epoch);
      map.adoptAtlasEpoch(atlas.epoch);
    } else if (atlasStale) {
      map.invalidateAtlas(atlas.epoch);
    }
    map.add(frame.newGlyphs);
    if (map.recovering) {
      map.scanCells(
        frame.cells,
        frame.cols,
        resync ? [{ start: 0, end: frame.rows - 1 }] : frame.dirtyRanges,
      );
    }

    map.shedBacklog(frame.cells, frame.cols, frame.rows);
    const { full } = map.process(
      atlas,
      budget,
      resync ? FIRST_FRAME_RASTER_BUDGET_MS : undefined,
    );
    atlas.commit();
    if (full) lease.requestFlush();
    else if (map.pending) this.#schedule();

    // Old indices no longer address the same glyphs after an atlas flush.
    if (atlasStale && hasFrame) {
      this.#heldRows = null;
      return false;
    }
    const pending = !full && map.pending > 0;
    if (pending) {
      this.#heldRows ??= {
        start: frame.rows,
        end: -1,
        until: performance.now() + GLYPH_HOLD_MS,
      };
    }
    const held = this.#heldRows;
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
    const map = this.#glyphMap;
    if (this.#glyphMapBuffer?.size !== map.capacity * 4) {
      this.#glyphMapBuffer?.destroy();
      this.#glyphMapBuffer = this.#createGlyphMapBuffer(device, map.capacity);
      map.markAllDirty();
      this.#bindGroupDirty = true;
    }
    const dirty = map.takeDirty();
    if (dirty && this.#glyphMapBuffer) {
      const count = Math.min(dirty.end, map.capacity - 1) - dirty.start + 1;
      device.queue.writeBuffer(
        this.#glyphMapBuffer,
        dirty.start * 4,
        map.entries,
        dirty.start,
        count,
      );
      this.#uploadCount += 1;
      this.#uploadedBytes += count * 4;
    }
    return dirty !== null;
  }

  /** Uploads the highlight mask only when it changes; frees it when empty. */
  updateSearchMask(
    search: GhosttySearchController,
    device: GPUDevice,
  ): boolean {
    const revision = search.maskRevision;
    if (revision === this.#searchRevision) return false;
    this.#searchRevision = revision;
    const mask = search.viewportMaskBytes();
    if (!mask) {
      if (!this.#searchBuffer) return false;
      this.#searchBuffer.destroy();
      this.#searchBuffer = null;
      this.#searchScratch = new Uint8Array(0);
      this.#bindGroupDirty = true;
      return true;
    }
    const packed = packSearchMask(mask, this.#searchScratch);
    if (packed.buffer !== this.#searchScratch.buffer) {
      this.#searchScratch = new Uint8Array(packed.buffer as ArrayBuffer);
    }
    if (!this.#searchBuffer || this.#searchBuffer.size !== packed.byteLength) {
      this.#searchBuffer?.destroy();
      this.#searchBuffer = device.createBuffer({
        label: "Tyller terminal search mask",
        size: packed.byteLength,
        usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST,
      });
      this.#bindGroupDirty = true;
    }
    device.queue.writeBuffer(this.#searchBuffer, 0, packed);
    this.#uploadCount += 1;
    this.#uploadedBytes += packed.byteLength;
    return true;
  }

  updateBindGroup(resources: WebGpuSharedResources): boolean {
    const lease = this.#atlasLease;
    if (
      !lease ||
      !this.#uniformBuffer ||
      !this.#cellsBuffer ||
      !this.#glyphMapBuffer
    )
      return false;
    const atlas = lease.atlas;
    if (
      !this.#bindGroupDirty &&
      this.#bindGroup &&
      atlas.generation === this.#boundAtlasGeneration
    )
      return false;
    this.#bindGroup = resources.device.createBindGroup({
      label: "Tyller terminal surface bindings",
      layout: resources.bindGroupLayout,
      entries: [
        { binding: 0, resource: { buffer: this.#uniformBuffer } },
        { binding: 1, resource: { buffer: this.#cellsBuffer } },
        { binding: 2, resource: { buffer: this.#glyphMapBuffer } },
        { binding: 3, resource: { buffer: atlas.tableBuffer } },
        {
          binding: 4,
          resource: { buffer: this.#searchBuffer ?? resources.emptyStorage },
        },
        { binding: 5, resource: atlas.coverageTextureView },
        { binding: 6, resource: atlas.colorTextureView },
      ],
    });
    this.#boundAtlasGeneration = atlas.generation;
    this.#bindGroupDirty = false;
    return true;
  }

  /** Packs the uniform and uploads it when it differs from what the GPU holds. */
  uploadUniform(state: ScreenUniformState, device: GPUDevice): boolean {
    const buffer = this.#uniformBuffer;
    if (!buffer) return false;
    this.#screen.pack(state);
    if (!this.#screen.changed()) return false;
    device.queue.writeBuffer(buffer, 0, this.#screen.data);
    this.#screen.markUploaded();
    this.#uploadCount += 1;
    this.#uploadedBytes += SCREEN_UNIFORM_BYTES;
    return true;
  }

  diagnostics() {
    const bufferBytes =
      (this.#cellsBuffer?.size ?? 0) +
      (this.#uniformBuffer?.size ?? 0) +
      (this.#glyphMapBuffer?.size ?? 0) +
      (this.#searchBuffer?.size ?? 0);
    return {
      cellCompactions: this.#cellCompactionCount,
      cellCapacity: this.#cellCapacity,
      bufferBytes,
      cpuBufferBytes:
        this.#screen.data.byteLength +
        this.#glyphMap.byteSize +
        this.#searchScratch.byteLength,
      gpuBufferBytes: bufferBytes,
      uploads: this.#uploadCount,
      uploadedBytes: this.#uploadedBytes,
      pendingGlyphs: this.#glyphMap.pending,
    };
  }
}
