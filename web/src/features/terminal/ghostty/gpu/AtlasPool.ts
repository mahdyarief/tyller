import type { FrameCompletion } from "./FrameCompletion";
import { GlyphAtlas } from "./GlyphAtlas";
import type { TerminalFontMetrics } from "./terminalVisuals";
import type { WebGpuSharedResources } from "./WebGpuSharedResources";
import {
  ATLAS_FLUSH_COOLDOWN_MS,
  ATLAS_IDLE_TTL_MS,
  type AtlasEntry,
  fontAtlasKey,
  type GlyphAtlasLease,
  MAX_ATLAS_COUNT,
  MAX_WARM_UNUSED_ATLASES,
  toError,
  type WebGpuRuntimeStats,
  type WebGpuRuntimeSurface,
} from "./webGpuRuntimeTypes";

type AtlasPoolHooks = {
  /** The live device; throws while there is none. */
  readonly device: () => GPUDevice;
  readonly schedule: (surface: WebGpuRuntimeSurface) => void;
};

type AtlasPoolStats = Pick<
  WebGpuRuntimeStats,
  | "atlasCount"
  | "atlasBytes"
  | "atlasCpuBytes"
  | "glyphCount"
  | "atlasUploads"
  | "atlasUploadedBytes"
  | "unusedAtlasCount"
  | "atlasFlushes"
  | "atlasGrowths"
  | "atlasCapacityFailures"
  | "stagingBytes"
>;

/** The glyph atlases, one per font and scale, shared by every pane that uses that font. */
export class AtlasPool {
  private readonly entries = new Map<string, AtlasEntry>();
  private reapDeferred = false;
  private reapTimer: ReturnType<typeof setTimeout> | null = null;
  private disposed = false;

  constructor(
    /** The panes the runtime currently draws. */
    private readonly surfaces: ReadonlySet<WebGpuRuntimeSurface>,
    private readonly hooks: AtlasPoolHooks,
  ) {}

  acquire(
    metrics: TerminalFontMetrics,
    user?: WebGpuRuntimeSurface,
  ): GlyphAtlasLease {
    const key = fontAtlasKey(metrics);
    let entry = this.entries.get(key);
    if (!entry) {
      this.evictUnused();
      if (this.entries.size >= MAX_ATLAS_COUNT) {
        throw new Error(
          `Terminal glyph atlas budget exhausted (${MAX_ATLAS_COUNT} active atlases)`,
        );
      }
      entry = {
        key,
        users: new Set<WebGpuRuntimeSurface>(),
        atlas: new GlyphAtlas(this.hooks.device(), metrics),
        references: 0,
        lastUsed: performance.now(),
        flushRequested: false,
        lastFlush: Number.NEGATIVE_INFINITY,
        seenGeneration: 0,
      };
      entry.seenGeneration = entry.atlas.generation;
      this.entries.set(key, entry);
    }
    const owned = entry;
    owned.atlas.resume(this.hooks.device());
    owned.references += 1;
    if (user) owned.users.add(user);
    owned.lastUsed = performance.now();
    this.scheduleReap();

    let released = false;
    return {
      key,
      atlas: owned.atlas,
      requestFlush: () => {
        if (released || owned.flushRequested) return;
        owned.flushRequested = true;
        const wait =
          owned.lastFlush + ATLAS_FLUSH_COOLDOWN_MS - performance.now();
        if (wait <= 0) {
          for (const surface of owned.users) this.hooks.schedule(surface);
          return;
        }
        // A working set larger than the atlas must not flush every frame.
        setTimeout(() => {
          for (const surface of owned.users) this.hooks.schedule(surface);
        }, wait);
      },
      release: () => {
        if (released) return;
        released = true;
        owned.references = Math.max(0, owned.references - 1);
        if (user) owned.users.delete(user);
        owned.lastUsed = performance.now();
        this.scheduleReap();
      },
    };
  }

  stats(): AtlasPoolStats {
    let atlasBytes = 0;
    let atlasCpuBytes = 0;
    let glyphCount = 0;
    let atlasUploads = 0;
    let atlasUploadedBytes = 0;
    let unusedAtlasCount = 0;
    let atlasFlushes = 0;
    let atlasGrowths = 0;
    let atlasCapacityFailures = 0;
    let stagingBytes = 0;
    for (const entry of this.entries.values()) {
      atlasBytes += entry.atlas.byteSize;
      atlasCpuBytes += entry.atlas.cpuByteSize;
      glyphCount += entry.atlas.glyphCount;
      atlasUploads += entry.atlas.uploadCount;
      atlasUploadedBytes += entry.atlas.uploadedBytes;
      atlasFlushes += entry.atlas.flushCount;
      atlasGrowths += entry.atlas.growthCount;
      atlasCapacityFailures += entry.atlas.capacityFailureCount;
      stagingBytes += entry.atlas.retiredBytes;
      if (entry.references === 0) unusedAtlasCount += 1;
    }
    return {
      atlasCount: this.entries.size,
      atlasBytes,
      atlasCpuBytes,
      glyphCount,
      atlasUploads,
      atlasUploadedBytes,
      unusedAtlasCount,
      atlasFlushes,
      atlasGrowths,
      atlasCapacityFailures,
      stagingBytes,
    };
  }

  /** The device is gone; the atlases stay and resume on the next one. */
  suspend(): void {
    for (const entry of this.entries.values()) entry.atlas.suspend();
  }

  clear(): void {
    if (this.reapTimer !== null) clearTimeout(this.reapTimer);
    this.reapTimer = null;
    for (const entry of this.entries.values()) entry.atlas.dispose();
    this.entries.clear();
  }

  dispose(): void {
    this.disposed = true;
    this.clear();
  }

  rebindUsers(resources: WebGpuSharedResources): void {
    for (const entry of this.entries.values()) {
      const generation = entry.atlas.generation;
      if (generation === entry.seenGeneration) continue;
      entry.seenGeneration = generation;
      for (const surface of entry.users) {
        if (!this.surfaces.has(surface)) continue;
        try {
          surface.rebindAtlas?.(resources);
        } catch (error) {
          surface.handleRuntimeError(toError(error));
        }
      }
    }
  }

  /**
   * Flushes the atlases that asked for it (between frames, before any pane prepares). A flush
   * invalidates every glyph index, so each user prepares in this very frame whatever its pace:
   * a pane that waited for its tick would be drawn with indices that now name other glyphs.
   */
  applyFlushes(
    batch: Set<WebGpuRuntimeSurface>,
    moved: Set<WebGpuRuntimeSurface>,
  ): void {
    const now = performance.now();
    for (const entry of this.entries.values()) {
      if (!entry.flushRequested || !entry.atlas.active) continue;
      if (now < entry.lastFlush + ATLAS_FLUSH_COOLDOWN_MS) continue;
      entry.flushRequested = false;
      entry.lastFlush = now;
      entry.atlas.flush();
      for (const surface of entry.users) {
        if (!this.surfaces.has(surface)) continue;
        batch.add(surface);
        moved.add(surface);
      }
    }
  }

  /**
   * Anything an atlas replaced this frame may still be named by commands
   * just submitted; without a submission (`frames` null) nothing can reference it.
   */
  releaseRetired(frames: FrameCompletion | null): void {
    let completion: Promise<unknown> | null = null;
    for (const entry of this.entries.values()) {
      if (!entry.atlas.hasRetired) continue;
      if (frames) completion ??= frames.confirm();
      entry.atlas.releaseRetired(completion);
    }
  }

  /** Reaps what an earlier pass had to leave because retired textures were still in use. */
  reapLeftover(): void {
    if (!this.reapDeferred) return;
    this.reapDeferred = false;
    this.scheduleReap();
  }

  private evictUnused(): void {
    if (this.entries.size < MAX_ATLAS_COUNT) return;
    let oldest: AtlasEntry | null = null;
    for (const entry of this.entries.values()) {
      if (entry.references > 0 || entry.atlas.hasRetired) continue;
      if (!oldest || entry.lastUsed < oldest.lastUsed) oldest = entry;
    }
    if (!oldest) return;
    oldest.atlas.dispose();
    this.entries.delete(oldest.key);
  }

  private scheduleReap(): void {
    if (this.reapTimer !== null) clearTimeout(this.reapTimer);
    this.reapTimer = null;
    if (this.disposed) return;

    const unused = [...this.entries.values()]
      .filter((entry) => entry.references === 0)
      .sort((left, right) => right.lastUsed - left.lastUsed);
    for (const entry of unused.slice(MAX_WARM_UNUSED_ATLASES)) {
      if (entry.atlas.hasRetired) {
        this.reapDeferred = true;
        continue;
      }
      entry.atlas.dispose();
      this.entries.delete(entry.key);
    }

    const warm = unused[0];
    if (!warm || !this.entries.has(warm.key)) return;
    if (warm.atlas.hasRetired) {
      this.reapDeferred = true;
      return;
    }
    const remaining = Math.max(
      1,
      Math.ceil(ATLAS_IDLE_TTL_MS - (performance.now() - warm.lastUsed)),
    );
    this.reapTimer = setTimeout(() => {
      this.reapTimer = null;
      this.reapIdle();
    }, remaining);
  }

  private reapIdle(): void {
    if (this.disposed) return;
    const now = performance.now();
    for (const entry of this.entries.values()) {
      if (entry.references === 0 && now - entry.lastUsed >= ATLAS_IDLE_TTL_MS) {
        if (entry.atlas.hasRetired) {
          this.reapDeferred = true;
          continue;
        }
        entry.atlas.dispose();
        this.entries.delete(entry.key);
      }
    }
    this.scheduleReap();
  }
}
