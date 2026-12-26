import type { WebGpuSharedResources } from "./WebGpuSharedResources";
import type { GlyphAtlas } from "./GlyphAtlas";
import type { RasterBudget } from "./TerminalGlyphMap";
import type { GcPressureStats } from "./GcPressureMirror";
import type { TerminalFontMetrics } from "./terminalVisuals";
import type { WindowCanvasPane, WindowCanvasStats } from "./WebGpuWindowCanvas";

export const MAX_ATLAS_COUNT = 8;
export const MAX_WARM_UNUSED_ATLASES = 1;
export const ATLAS_IDLE_TTL_MS = 30_000;
export const MAX_IN_FLIGHT_FRAMES = 2;
export const GPU_COMPLETION_TIMEOUT_MS = 5_000;
/** Glyph rasterization allowed per frame across all surfaces. */
export const RASTER_BUDGET_MS = 2;
/** Larger allowance for a surface's first frame, so text appears whole. */
export const FIRST_FRAME_RASTER_BUDGET_MS = 8;
export const ATLAS_FLUSH_COOLDOWN_MS = 250;

export interface WebGpuRuntimeSurface extends WindowCanvasPane {
  handleWindowFocus?(focused: boolean): void;
  /**
   * Uploads whatever changed since the last frame (cells, glyphs, uniform). True when the
   * pane's pixels differ and a window frame must draw them. Encodes nothing: the window
   * canvas draws every visible pane after all surfaces prepared.
   */
  prepareFrame(
    resources: WebGpuSharedResources,
    budget?: RasterBudget,
  ): boolean;
  /** The pane's first frame reached the screen: its DOM background can step aside. */
  handleCanvasRevealed?(): void;
  /**
   * The shared glyph atlas replaced a texture or its table since this pane bound them (another
   * pane grew it). Rebinds without uploading anything, so the pane never draws a destroyed
   * resource whatever its pace. Called after every pane prepared, before the window encodes.
   */
  rebindAtlas?(resources: WebGpuSharedResources): void;
  handleRuntimeReset(resources: WebGpuSharedResources): void;
  handleRuntimeError(error: Error): void;
  /** Pause or resume. Pausing stops rendering and timers and releases no GPU resource. */
  handleVisibilityChange(visible: boolean): void;
  /** The device is gone: drop what belongs to it, keep the canvas for the replacement. */
  handleDeviceLoss(): void;
  isFocused(): boolean;
}

export type AtlasEntry = {
  readonly key: string;
  readonly users: Set<WebGpuRuntimeSurface>;
  readonly atlas: GlyphAtlas;
  references: number;
  lastUsed: number;
  flushRequested: boolean;
  lastFlush: number;
  /** Atlas generation the users were last rebound for (see `rebindAtlasUsers`). */
  seenGeneration: number;
};

export type GlyphAtlasLease = {
  readonly key: string;
  readonly atlas: GlyphAtlas;
  /**
   * The atlas is full at its largest size. The runtime flushes it before the
   * next frame; every user then re-rasterizes the glyphs it shows.
   */
  requestFlush(): void;
  release(): void;
};

export type WebGpuCanvasStats = {
  /** Window canvases with at least one pane, and the ones kept for the next area. */
  readonly active: number;
  readonly idle: number;
  readonly parked: number;
  readonly colorBytes: number;
  readonly created: number;
  readonly reused: number;
  readonly reconfigured: number;
  readonly destroyed: number;
  /** Backing-store allocations over all window canvases (a tab switch adds none). */
  readonly backingStoreResizes: number;
  readonly windowFrames: number;
  readonly windows: readonly WindowCanvasStats[];
};

export type WebGpuRuntimeStats = {
  readonly canvases: WebGpuCanvasStats;
  readonly gcMirror: GcPressureStats;
  readonly generation: number;
  readonly surfaceCount: number;
  readonly atlasCount: number;
  readonly atlasBytes: number;
  readonly atlasCpuBytes: number;
  readonly glyphCount: number;
  readonly atlasUploads: number;
  readonly atlasUploadedBytes: number;
  readonly unusedAtlasCount: number;
  readonly atlasFlushes: number;
  readonly atlasGrowths: number;
  readonly atlasCapacityFailures: number;
  readonly submittedFrames: number;
  readonly deviceRecoveries: number;
  readonly recoveryPending: boolean;
  readonly pendingSurfaces: number;
  readonly windowFocused: boolean;
  readonly targetFrameIntervalMs: number;
  readonly frameScheduled: boolean;
  readonly healthy: boolean;
  readonly lastError: string | null;
  readonly inFlightFrames: number;
  readonly peakInFlightFrames: number;
  readonly stagingBytes: number;
  /** Animation-frame callbacks run, and how many of them found no pane due. */
  readonly animationFrames: number;
  readonly idleAnimationFrames: number;
  /** Timer wakeups used to sleep until a frame is due. */
  readonly timerWakeups: number;
  /** `onSubmittedWorkDone` waits issued, and how long they took to resolve. */
  readonly workDoneWaits: number;
  readonly workDoneLatency: LatencyStats;
  /** Frame requests that found the in-flight bound reached and had to wait for a confirmation. */
  readonly stalledFrameRequests: number;
  /** Time from a pane turning dirty to the start of the frame that draws it. */
  readonly frameLatency: {
    readonly focused: LatencyStats;
    readonly background: LatencyStats;
  };
};

type LatencyStats = {
  readonly count: number;
  readonly sumMs: number;
  readonly maxMs: number;
};

export class LatencyTracker {
  count = 0;
  sumMs = 0;
  maxMs = 0;
  record(ms: number): void {
    this.count += 1;
    this.sumMs += ms;
    if (ms > this.maxMs) this.maxMs = ms;
  }
  snapshot(): LatencyStats {
    return { count: this.count, sumMs: this.sumMs, maxMs: this.maxMs };
  }
}

export function fontAtlasKey(metrics: TerminalFontMetrics): string {
  const font = metrics.font;
  return [
    font.family,
    font.size,
    font.weight,
    font.lineHeight,
    font.letterSpacing,
    font.symbols ?? 0,
    metrics.scale,
    metrics.deviceCellWidth,
    metrics.deviceCellHeight,
    metrics.deviceBaseline,
  ].join("|");
}

/** A per-frame wall-clock allowance for glyph rasterization. */
export function createRasterBudget(limitMs: number): RasterBudget {
  const start = performance.now();
  return {
    exhausted: (allowanceMs = limitMs) =>
      performance.now() - start >= allowanceMs,
  };
}

export function toError(error: unknown): Error {
  return error instanceof Error ? error : new Error(String(error));
}
