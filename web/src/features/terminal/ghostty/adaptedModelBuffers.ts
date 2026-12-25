import type {
  PackedTerminalViewport,
  TerminalDamage,
} from "@/features/terminal/backend/contracts";
import type {
  TyllerGhosttyGpuRenderState,
  TyllerGhosttyRenderBase,
  TyllerGhosttyRenderState,
  TyllerGhosttyTerminal,
} from "@tyller/ghostty-core/adapted";
import { CELL_STRIDE, type TerminalCellReader } from "./core/packedCells";
import type {
  GhosttyGpuFrame,
  GhosttyGpuFrameOptions,
  GhosttyRenderFormat,
} from "./GhosttyTerminalModel";
import {
  FULL_DAMAGE,
  GhosttyRenderCellView,
  NO_DAMAGE,
  NO_GLYPHS,
  NO_RANGES,
  damageFromRenderState,
  mergeDamage,
  packRenderState,
} from "./adaptedModelHelpers";

export class AdaptedModelBuffers {
  readonly directCellReader = new GhosttyRenderCellView();
  pendingDamage: TerminalDamage = FULL_DAMAGE;
  pendingCellDamage: TerminalDamage = FULL_DAMAGE;
  renderState: TyllerGhosttyRenderState | null = null;
  gpuState: TyllerGhosttyGpuRenderState | null = null;
  renderFormatValue: GhosttyRenderFormat = "soa";
  renderStateCurrent = false;
  packedViewport = new Uint8Array(0);
  packedRenderVersion = -1;
  renderVersion = 0;
  renderStateUpdateCount = 0;
  presentationResourcesReleased = false;
  damageNeedsResolution = false;

  constructor(private readonly terminal: TyllerGhosttyTerminal) {}

  invalidate(): void { this.renderStateCurrent = false; }

  release(): void {
    if (this.presentationResourcesReleased) return;
    this.renderState = null;
    this.gpuState = null;
    this.directCellReader.clear();
    this.renderStateCurrent = false;
    this.packedViewport = new Uint8Array(0);
    this.packedRenderVersion = -1;
    this.terminal.releaseRenderState();
    this.presentationResourcesReleased = true;
    this.pendingDamage = FULL_DAMAGE;
    this.pendingCellDamage = FULL_DAMAGE;
    this.damageNeedsResolution = false;
  }

  compact(): void {
    this.directCellReader.clear();
    this.terminal.compactRenderState();
    this.renderState = null;
    this.gpuState = null;
    this.renderStateCurrent = false;
    this.packedViewport = new Uint8Array(0);
    this.packedRenderVersion = -1;
    this.pendingDamage = FULL_DAMAGE;
    this.pendingCellDamage = FULL_DAMAGE;
    this.damageNeedsResolution = false;
  }

  dispose(): void {
    this.renderState = null;
    this.gpuState = null;
    this.directCellReader.clear();
    this.packedViewport = new Uint8Array(0);
  }

  ensureCurrentState(): TyllerGhosttyRenderBase {
    return this.renderFormatValue === "gpu" ? this.ensureGpuState() : this.ensureRenderState();
  }

  ensureRenderState(): TyllerGhosttyRenderState {
    if (this.renderFormatValue !== "soa") this.switchRenderFormat("soa");
    const state = this.renderState;
    if (!this.renderStateCurrent || !state || state.codepoints.buffer.byteLength === 0) {
      this.renderState = this.terminal.updateRenderState();
      this.renderStateCurrent = true;
      this.renderVersion += 1;
      this.renderStateUpdateCount += 1;
      this.presentationResourcesReleased = false;
      if (this.damageNeedsResolution) {
        this.pendingDamage = mergeDamage(this.pendingDamage, damageFromRenderState(this.renderState));
      }
    }
    const current = this.renderState;
    if (!current) throw new Error("Ghostty render state is unavailable");
    return current;
  }

  ensureGpuState(): TyllerGhosttyGpuRenderState {
    if (this.renderFormatValue !== "gpu") this.switchRenderFormat("gpu");
    const state = this.gpuState;
    if (!this.renderStateCurrent || !state) {
      const next = this.terminal.updateGpuRenderState();
      this.gpuState = next;
      this.renderStateCurrent = true;
      this.renderVersion += 1;
      this.renderStateUpdateCount += 1;
      this.presentationResourcesReleased = false;
      this.pendingCellDamage = mergeDamage(this.pendingCellDamage, damageFromRenderState(next));
      return next;
    }
    if (state.cellsBytes.buffer !== this.terminal.wasmMemory.buffer) {
      this.gpuState = this.terminal.readGpuRenderState();
      return this.gpuState;
    }
    return state;
  }

  switchRenderFormat(format: GhosttyRenderFormat): void {
    this.terminal.setRenderFormat(format);
    this.renderFormatValue = format;
    this.renderState = null;
    this.gpuState = null;
    this.directCellReader.clear();
    this.renderStateCurrent = false;
    this.packedViewport = new Uint8Array(0);
    this.packedRenderVersion = -1;
    this.pendingDamage = FULL_DAMAGE;
    this.pendingCellDamage = FULL_DAMAGE;
  }

  consumeDamage(): TerminalDamage {
    let damage = this.pendingDamage;
    if (this.damageNeedsResolution) {
      damage = mergeDamage(damage, damageFromRenderState(this.ensureRenderState()));
    } else if (damage.kind !== "none") {
      this.ensureRenderState();
    }
    this.pendingDamage = NO_DAMAGE;
    this.damageNeedsResolution = false;
    return damage;
  }

  consumeGpuFrame(
    options: GhosttyGpuFrameOptions = {},
  ): GhosttyGpuFrame & { readonly memory: WebAssembly.Memory } {
    const state = this.ensureGpuState();
    const cellDamage = options.resync ? FULL_DAMAGE : this.pendingCellDamage;
    const damage = options.resync ? FULL_DAMAGE : mergeDamage(this.pendingDamage, cellDamage);
    this.pendingDamage = NO_DAMAGE;
    this.pendingCellDamage = NO_DAMAGE;
    this.damageNeedsResolution = false;
    const pending = options.resync ? this.terminal.gpuGlyphTable() : this.terminal.pendingGpuGlyphs();
    const newGlyphs = pending.isEmpty ? NO_GLYPHS : pending.toArray();
    this.terminal.acknowledgeGpuGlyphs();
    const fullDamage = cellDamage.kind === "full";
    return {
      rows: state.rows, cols: state.cols, epoch: state.epoch, fullDamage,
      dirtyRanges: fullDamage ? [{ start: 0, end: state.rows - 1 }] : cellDamage.kind === "rows" ? cellDamage.ranges : NO_RANGES,
      damage, cells: state.cellsBytes, memory: this.terminal.wasmMemory,
      blinkingCells: state.blinkingCells, glyphCount: state.glyphCount, newGlyphs,
    };
  }

  viewport(): PackedTerminalViewport {
    const state = this.ensureRenderState();
    if (this.packedRenderVersion !== this.renderVersion) {
      this.packedViewport = packRenderState(state, this.packedViewport);
      this.packedRenderVersion = this.renderVersion;
    }
    return { bytes: this.packedViewport, cellCount: state.cellCount, cellStride: CELL_STRIDE, cols: state.cols, rows: state.rows };
  }

  renderCells(): TerminalCellReader {
    this.directCellReader.update(this.ensureRenderState());
    return this.directCellReader;
  }
}
