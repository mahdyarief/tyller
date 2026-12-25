import { GlyphAtlas } from "./GlyphAtlas";
import type { TerminalFontMetrics } from "./terminalVisuals";
import type { WebGpuSharedResources } from "./WebGpuSharedResources";
import {
  ATLAS_FLUSH_COOLDOWN_MS, ATLAS_IDLE_TTL_MS, type AtlasEntry, type GlyphAtlasLease,
  MAX_ATLAS_COUNT, MAX_WARM_UNUSED_ATLASES, type WebGpuRuntimeSurface, fontAtlasKey, toError,
} from "./webGpuRuntimeTypes";

export class WebGpuAtlasPool {
  private readonly atlases = new Map<string, AtlasEntry>();
  private reapDeferred = false;
  private reapTimer: ReturnType<typeof setTimeout> | null = null;

  constructor(
    private readonly isDisposed: () => boolean,
    private readonly getDevice: () => GPUDevice,
    private readonly hasSurface: (surface: WebGpuRuntimeSurface) => boolean,
    private readonly schedule: (surface: WebGpuRuntimeSurface) => void,
    private readonly addMoved: (surface: WebGpuRuntimeSurface) => void,
  ) {}

  acquire(metrics: TerminalFontMetrics, user?: WebGpuRuntimeSurface): GlyphAtlasLease {
    const key = fontAtlasKey(metrics);
    let entry = this.atlases.get(key);
    if (!entry) {
      this.evictUnused();
      if (this.atlases.size >= MAX_ATLAS_COUNT) {
        throw new Error(`Terminal glyph atlas budget exhausted (${MAX_ATLAS_COUNT} active atlases)`);
      }
      entry = {
        key,
        users: new Set<WebGpuRuntimeSurface>(),
        atlas: new GlyphAtlas(this.getDevice(), metrics),
        references: 0,
        lastUsed: performance.now(),
        flushRequested: false,
        lastFlush: Number.NEGATIVE_INFINITY,
        seenGeneration: 0,
      };
      entry.seenGeneration = entry.atlas.generation;
      this.atlases.set(key, entry);
    }
    const owned = entry;
    owned.atlas.resume(this.getDevice());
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
        const wait = owned.lastFlush + ATLAS_FLUSH_COOLDOWN_MS - performance.now();
        if (wait <= 0) { for (const surface of owned.users) this.schedule(surface); return; }
        // A working set larger than the atlas must not flush every frame.
        setTimeout(() => { for (const surface of owned.users) this.schedule(surface); }, wait);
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

  applyFlushes(batch: Set<WebGpuRuntimeSurface>): void {
    const now = performance.now();
    for (const entry of this.atlases.values()) {
      if (!entry.flushRequested || !entry.atlas.active) continue;
      if (now < entry.lastFlush + ATLAS_FLUSH_COOLDOWN_MS) continue;
      entry.flushRequested = false;
      entry.lastFlush = now;
      entry.atlas.flush();
      for (const surface of entry.users) {
        if (!this.hasSurface(surface)) continue;
        batch.add(surface);
        this.addMoved(surface);
      }
    }
  }

  rebindUsers(resources: WebGpuSharedResources): void {
    for (const entry of this.atlases.values()) {
      const generation = entry.atlas.generation;
      if (generation === entry.seenGeneration) continue;
      entry.seenGeneration = generation;
      for (const surface of entry.users) {
        if (!this.hasSurface(surface)) continue;
        try { surface.rebindAtlas?.(resources); }
        catch (error) { surface.handleRuntimeError(toError(error)); }
      }
    }
  }

  releaseRetired(submitted: boolean, confirmFrames: () => Promise<unknown>): void {
    let completion: Promise<unknown> | null = null;
    for (const entry of this.atlases.values()) {
      if (!entry.atlas.hasRetired) continue;
      if (submitted) completion ??= confirmFrames();
      entry.atlas.releaseRetired(completion);
    }
  }

  flushDeferredReap(): void {
    if (this.reapDeferred) { this.reapDeferred = false; this.scheduleReap(); }
  }

  suspendAll(): void { for (const entry of this.atlases.values()) entry.atlas.suspend(); }

  disposeAll(): void {
    if (this.reapTimer !== null) clearTimeout(this.reapTimer);
    this.reapTimer = null;
    for (const entry of this.atlases.values()) entry.atlas.dispose();
    this.atlases.clear();
  }

  collectStats() {
    let atlasBytes = 0, atlasCpuBytes = 0, glyphCount = 0, atlasUploads = 0;
    let atlasUploadedBytes = 0, unusedAtlasCount = 0, atlasFlushes = 0;
    let atlasGrowths = 0, atlasCapacityFailures = 0, stagingBytes = 0;
    for (const entry of this.atlases.values()) {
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
      atlasCount: this.atlases.size, atlasBytes, atlasCpuBytes, glyphCount, atlasUploads,
      atlasUploadedBytes, unusedAtlasCount, atlasFlushes, atlasGrowths, atlasCapacityFailures, stagingBytes,
    };
  }

  private evictUnused(): void {
    if (this.atlases.size < MAX_ATLAS_COUNT) return;
    let oldest: AtlasEntry | null = null;
    for (const entry of this.atlases.values()) {
      if (entry.references > 0 || entry.atlas.hasRetired) continue;
      if (!oldest || entry.lastUsed < oldest.lastUsed) oldest = entry;
    }
    if (!oldest) return;
    oldest.atlas.dispose();
    this.atlases.delete(oldest.key);
  }

  private scheduleReap(): void {
    if (this.reapTimer !== null) clearTimeout(this.reapTimer);
    this.reapTimer = null;
    if (this.isDisposed()) return;
    const unused = [...this.atlases.values()]
      .filter((entry) => entry.references === 0)
      .sort((left, right) => right.lastUsed - left.lastUsed);
    for (const entry of unused.slice(MAX_WARM_UNUSED_ATLASES)) {
      if (entry.atlas.hasRetired) { this.reapDeferred = true; continue; }
      entry.atlas.dispose();
      this.atlases.delete(entry.key);
    }
    const warm = unused[0];
    if (!warm || !this.atlases.has(warm.key)) return;
    if (warm.atlas.hasRetired) { this.reapDeferred = true; return; }
    const remaining = Math.max(1, Math.ceil(ATLAS_IDLE_TTL_MS - (performance.now() - warm.lastUsed)));
    this.reapTimer = setTimeout(() => { this.reapTimer = null; this.reapIdle(); }, remaining);
  }

  private reapIdle(): void {
    if (this.isDisposed()) return;
    const now = performance.now();
    for (const entry of this.atlases.values()) {
      if (entry.references === 0 && now - entry.lastUsed >= ATLAS_IDLE_TTL_MS) {
        if (entry.atlas.hasRetired) { this.reapDeferred = true; continue; }
        entry.atlas.dispose();
        this.atlases.delete(entry.key);
      }
    }
    this.scheduleReap();
  }
}
