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
import {
  damageFromRenderState,
  FULL_DAMAGE,
  GhosttyRenderCellView,
  mergeDamage,
  NO_DAMAGE,
  NO_GLYPHS,
  NO_RANGES,
  rendererFlags,
  rendererWidth,
} from "./adaptedModelHelpers";
import { CELL_STRIDE, type TerminalCellReader } from "./core/packedCells";
import type {
  GhosttyGpuFrame,
  GhosttyGpuFrameOptions,
  GhosttyRenderFormat,
} from "./ghosttyTerminalModel";

/** What the terminal shows, read when a frame needs it, and the damage no frame has drawn yet. */
export class AdaptedRenderState {
  updates = 0;
  readonly #terminal: TyllerGhosttyTerminal;
  readonly #cellView = new GhosttyRenderCellView();
  #format: GhosttyRenderFormat = "soa";
  #renderState: TyllerGhosttyRenderState | null = null;
  #gpuState: TyllerGhosttyGpuRenderState | null = null;
  #renderStateCurrent = false;
  #renderVersion = 0;
  #packedViewport = new Uint8Array(0);
  #packedRenderVersion = -1;
  #pendingDamage: TerminalDamage = FULL_DAMAGE;
  /** Record changes (GPU format) accumulated across updates since the last frame. */
  #pendingCellDamage: TerminalDamage = FULL_DAMAGE;
  #damageNeedsResolution = false;
  #released = false;

  constructor(terminal: TyllerGhosttyTerminal) {
    this.#terminal = terminal;
  }

  get format(): GhosttyRenderFormat {
    return this.#format;
  }

  /** The terminal's content changed; the rows are known at the next update. */
  written(): void {
    this.#renderStateCurrent = false;
    this.#damageNeedsResolution = true;
  }

  /** Everything must be read again and redrawn. */
  invalidate(): void {
    this.#renderStateCurrent = false;
    this.#pendingDamage = FULL_DAMAGE;
  }

  /** Redraws rows whose cells did not change. */
  addDamage(damage: TerminalDamage): void {
    this.#pendingDamage = mergeDamage(this.#pendingDamage, damage);
  }

  dispose(): void {
    this.#renderState = null;
    this.#gpuState = null;
    this.#cellView.clear();
    this.#packedViewport = new Uint8Array(0);
  }

  takeDamage(): TerminalDamage {
    let damage = this.#pendingDamage;
    if (this.#damageNeedsResolution) {
      damage = mergeDamage(damage, damageFromRenderState(this.renderState()));
    } else if (damage.kind !== "none") {
      this.renderState();
    }
    this.#pendingDamage = NO_DAMAGE;
    this.#damageNeedsResolution = false;
    return damage;
  }

  takeGpuFrame(
    state: TyllerGhosttyGpuRenderState,
    options: GhosttyGpuFrameOptions,
  ): GhosttyGpuFrame & { readonly memory: WebAssembly.Memory } {
    const cellDamage = options.resync ? FULL_DAMAGE : this.#pendingCellDamage;
    const damage = options.resync
      ? FULL_DAMAGE
      : mergeDamage(this.#pendingDamage, cellDamage);
    this.#pendingDamage = NO_DAMAGE;
    this.#pendingCellDamage = NO_DAMAGE;
    this.#damageNeedsResolution = false;

    // Read the pending window now: `state.newGlyphs` is a snapshot from the
    // update, which an earlier frame may already have delivered.
    const pending = options.resync
      ? this.#terminal.gpuGlyphTable()
      : this.#terminal.pendingGpuGlyphs();
    const newGlyphs = pending.isEmpty ? NO_GLYPHS : pending.toArray();
    this.#terminal.acknowledgeGpuGlyphs();

    const fullDamage = cellDamage.kind === "full";
    return {
      rows: state.rows,
      cols: state.cols,
      epoch: state.epoch,
      fullDamage,
      dirtyRanges: fullDamage
        ? [{ start: 0, end: state.rows - 1 }]
        : cellDamage.kind === "rows"
          ? cellDamage.ranges
          : NO_RANGES,
      damage,
      cells: state.cellsBytes,
      memory: this.#terminal.wasmMemory,
      blinkingCells: state.blinkingCells,
      glyphCount: state.glyphCount,
      newGlyphs,
    };
  }

  viewport(): PackedTerminalViewport {
    const state = this.renderState();
    if (this.#packedRenderVersion !== this.#renderVersion) {
      this.#packedViewport = packRenderState(state, this.#packedViewport);
      this.#packedRenderVersion = this.#renderVersion;
    }
    return {
      bytes: this.#packedViewport,
      cellCount: state.cellCount,
      cellStride: CELL_STRIDE,
      cols: state.cols,
      rows: state.rows,
    };
  }

  cells(): TerminalCellReader {
    this.#cellView.update(this.renderState());
    return this.#cellView;
  }

  release(): void {
    if (this.#released) return;
    this.#renderState = null;
    this.#gpuState = null;
    this.#cellView.clear();
    this.#renderStateCurrent = false;
    this.#packedViewport = new Uint8Array(0);
    this.#packedRenderVersion = -1;
    this.#terminal.releaseRenderState();
    this.#released = true;
    this.#pendingDamage = FULL_DAMAGE;
    this.#pendingCellDamage = FULL_DAMAGE;
    this.#damageNeedsResolution = false;
  }

  compact(): void {
    this.#cellView.clear();
    this.#terminal.compactRenderState();
    this.#renderState = null;
    this.#gpuState = null;
    this.#renderStateCurrent = false;
    this.#packedViewport = new Uint8Array(0);
    this.#packedRenderVersion = -1;
    this.#pendingDamage = FULL_DAMAGE;
    this.#pendingCellDamage = FULL_DAMAGE;
    this.#damageNeedsResolution = false;
  }

  /** Render state in whichever format the model currently produces. */
  currentState(): TyllerGhosttyRenderBase {
    return this.#format === "gpu" ? this.gpuState() : this.renderState();
  }

  renderState(): TyllerGhosttyRenderState {
    if (this.#format !== "soa") this.#switchRenderFormat("soa");
    const state = this.#renderState;
    if (
      !this.#renderStateCurrent ||
      !state ||
      state.codepoints.buffer.byteLength === 0
    ) {
      this.#renderState = this.#terminal.updateRenderState();
      this.#renderStateCurrent = true;
      this.#renderVersion += 1;
      this.updates += 1;
      this.#released = false;
      // Dirty rows describe only the latest update; keep earlier ones that no
      // frame has consumed yet (for example after a hover forced an update).
      if (this.#damageNeedsResolution) {
        this.#pendingDamage = mergeDamage(
          this.#pendingDamage,
          damageFromRenderState(this.#renderState),
        );
      }
    }
    const current = this.#renderState;
    if (!current) throw new Error("Ghostty render state is unavailable");
    return current;
  }

  gpuState(): TyllerGhosttyGpuRenderState {
    if (this.#format !== "gpu") this.#switchRenderFormat("gpu");
    const state = this.#gpuState;
    if (!this.#renderStateCurrent || !state) {
      const next = this.#terminal.updateGpuRenderState();
      this.#gpuState = next;
      this.#renderStateCurrent = true;
      this.#renderVersion += 1;
      this.updates += 1;
      this.#released = false;
      // Exact dirtiness is per update; accumulate it until a frame consumes it.
      this.#pendingCellDamage = mergeDamage(
        this.#pendingCellDamage,
        damageFromRenderState(next),
      );
      return next;
    }
    // Any WASM allocation (another terminal's output, a line read) can grow
    // the shared memory and detach every earlier view; the records themselves
    // are intact, so re-read the views without updating.
    if (state.cellsBytes.buffer !== this.#terminal.wasmMemory.buffer) {
      this.#gpuState = this.#terminal.readGpuRenderState();
      return this.#gpuState;
    }
    return state;
  }

  #switchRenderFormat(format: GhosttyRenderFormat): void {
    this.#terminal.setRenderFormat(format);
    this.#format = format;
    this.#renderState = null;
    this.#gpuState = null;
    this.#cellView.clear();
    this.#renderStateCurrent = false;
    this.#packedViewport = new Uint8Array(0);
    this.#packedRenderVersion = -1;
    this.#pendingDamage = FULL_DAMAGE;
    this.#pendingCellDamage = FULL_DAMAGE;
  }
}

/** Packs the cells into `packed`, or into a new array when the size changed. */
function packRenderState(
  state: TyllerGhosttyRenderState,
  packed: Uint8Array<ArrayBuffer>,
): Uint8Array<ArrayBuffer> {
  const byteLength = state.cellCount * CELL_STRIDE;
  const bytes =
    packed.byteLength === byteLength ? packed : new Uint8Array(byteLength);
  const words = new Uint32Array(bytes.buffer, bytes.byteOffset, byteLength / 4);
  const halves = new Uint16Array(
    bytes.buffer,
    bytes.byteOffset,
    byteLength / 2,
  );

  for (let index = 0; index < state.cellCount; index += 1) {
    const cellOffset = index * CELL_STRIDE;
    const colorOffset = index * 4;
    words[index * 4] = state.codepoints[index];
    bytes[cellOffset + 4] = state.foregroundRgba[colorOffset];
    bytes[cellOffset + 5] = state.foregroundRgba[colorOffset + 1];
    bytes[cellOffset + 6] = state.foregroundRgba[colorOffset + 2];
    bytes[cellOffset + 7] = state.backgroundRgba[colorOffset];
    bytes[cellOffset + 8] = state.backgroundRgba[colorOffset + 1];
    bytes[cellOffset + 9] = state.backgroundRgba[colorOffset + 2];
    bytes[cellOffset + 10] = rendererFlags(
      state.styleFlags[index],
      state.underlineStyles[index],
    );
    bytes[cellOffset + 11] = rendererWidth(state.widths[index]);
    halves[index * 8 + 6] = Math.min(0xffff, state.linkIds[index]);
    bytes[cellOffset + 14] = Math.min(0xff, state.graphemeLengths[index]);
    bytes[cellOffset + 15] = 0;
  }
  return bytes;
}
