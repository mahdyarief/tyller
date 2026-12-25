import { smoothHooks } from "@/core/smoothHooks";
import type { TerminalResizeSync } from "@/features/terminal/lib/terminalResizeSync";
import type { GhosttyTerminalModelApi } from "../GhosttyTerminalModel";
import type { GhosttySearchController } from "../search/GhosttySearchController";
import type { TerminalSelectionController } from "../selection/TerminalSelectionController";
import type { RasterBudget } from "./GlyphMap";
import { fitTerminalViewport, TERMINAL_RIGHT_GUTTER_CSS_PX } from "./TerminalFit";
import type { TerminalFitBounds, TerminalFitQueue } from "./TerminalFitQueue";
import { devicePixelScale, type TerminalFontMetrics, type TerminalGpuTheme } from "./terminalVisuals";
import type { TextContrast } from "./textContrast";
import { MAX_WEBGPU_SURFACE_CELLS } from "./WebGpuCellBuffer";
import type { WebGpuSharedResources } from "./WebGpuSharedResources";
import type { WebGpuTerminalSurfaceStats } from "./webGpuSurfaceDom";
import type { PaneBinding } from "./WebGpuWindowCanvas";
import type { WebGpuSurfaceBlink } from "./webGpuSurfaceBlink";
import type { WebGpuSurfaceBuffers } from "./webGpuSurfaceBuffers";

export function boundsFromResizeEntry(entry: ResizeObserverEntry, root: HTMLElement): TerminalFitBounds {
  const device = entry.devicePixelContentBoxSize?.[0];
  const origin = root.getBoundingClientRect();
  return {
    width: entry.contentRect.width,
    height: entry.contentRect.height,
    device: device ? { width: device.inlineSize, height: device.blockSize } : undefined,
    left: origin.left,
    top: origin.top,
  };
}

export function measureHostBounds(host: HTMLElement | null, root: HTMLElement): TerminalFitBounds {
  const rect = host?.getBoundingClientRect() ?? { width: 0, height: 0 };
  const origin = root.getBoundingClientRect();
  return { width: rect.width, height: rect.height, left: origin.left, top: origin.top };
}

export function reportBenchWant(benchId: number, bounds: TerminalFitBounds, metrics: TerminalFontMetrics): void {
  if (!__TYLLER_BENCH__) return;
  const fit = fitTerminalViewport(bounds.width, bounds.height, metrics, bounds.device, TERMINAL_RIGHT_GUTTER_CSS_PX);
  if (fit) smoothHooks()?.want(benchId, performance.now(), fit.cols, fit.rows);
}

export interface FitWebGpuHostParams {
  readonly bounds: TerminalFitBounds;
  readonly metrics: TerminalFontMetrics;
  readonly model: GhosttyTerminalModelApi;
  readonly resizeSync: TerminalResizeSync;
  readonly selection: TerminalSelectionController;
  readonly buffers: WebGpuSurfaceBuffers;
  readonly resizeInteractionActive: boolean;
  readonly observed: boolean;
  readonly scheduleRender: boolean;
  readonly benchId: number;
  readonly onScaleChanged: (scale: number) => TerminalFontMetrics;
  readonly onError: (error: Error) => void;
  readonly onDeferred: (bounds: TerminalFitBounds) => void;
  readonly onApplied: () => void;
  readonly updateScrollbar: () => void;
  readonly schedule: () => void;
}

export function fitWebGpuHost(p: FitWebGpuHostParams): void {
  const scale = devicePixelScale();
  const metrics = scale !== p.metrics.scale ? p.onScaleChanged(scale) : p.metrics;
  const fit = fitTerminalViewport(p.bounds.width, p.bounds.height, metrics, p.bounds.device, TERMINAL_RIGHT_GUTTER_CSS_PX);
  if (!fit) return;
  const { cols, rows, pixelWidth, pixelHeight } = fit;
  if (cols * rows > MAX_WEBGPU_SURFACE_CELLS) {
    p.onError(new Error(`Terminal surface exceeds ${MAX_WEBGPU_SURFACE_CELLS} visible cells`));
    return;
  }
  if (p.observed && p.resizeInteractionActive) {
    p.onDeferred(p.bounds);
    return;
  }
  const benchStart = __TYLLER_BENCH__ ? performance.now() : 0;
  const outcome = p.resizeSync.request(cols, rows);
  if (__TYLLER_BENCH__) {
    const now = performance.now();
    smoothHooks()?.have(p.benchId, now, p.model.cols, p.model.rows, outcome === "applied", now - benchStart);
  }
  const changed = outcome === "applied";
  if (changed) { p.onApplied(); p.selection.reconcile(); }
  if (changed || p.model.nativeInput) p.model.setPixelSize(pixelWidth, pixelHeight);
  if (changed) p.buffers.forceFullRedraw = true;
  p.updateScrollbar();
  if (p.scheduleRender && changed) p.schedule();
}

export interface PrepareWebGpuFrameParams {
  readonly resources: WebGpuSharedResources;
  readonly budget: RasterBudget;
  readonly model: GhosttyTerminalModelApi;
  readonly binding: PaneBinding;
  readonly buffers: WebGpuSurfaceBuffers;
  readonly blink: WebGpuSurfaceBlink;
  readonly selection: TerminalSelectionController;
  readonly search: GhosttySearchController;
  readonly theme: TerminalGpuTheme;
  readonly metrics: TerminalFontMetrics;
  readonly contrast: TextContrast;
  readonly compact: boolean;
  readonly resizeInteractionActive: boolean;
  readonly waitingForGesture: boolean;
  readonly benchId: number;
  readonly onRevision: (revision: number) => void;
  readonly contentRevision: number;
  readonly invalidateLinks: () => void;
  readonly updateScrollbar: () => void;
  readonly schedule: () => void;
  readonly onFrame?: () => void;
}

export function prepareWebGpuFrameBody(p: PrepareWebGpuFrameParams): boolean {
  const { model, buffers, resources, budget } = p;
  if (model.deferPresentation()) {
    return buffers.refreshHeldViewport(resources.device, p.binding.rect());
  }
  const revision = model.revision();
  if (revision !== p.contentRevision) { p.onRevision(revision); p.invalidateLinks(); }
  p.selection.reconcile();
  p.search.refreshOverlay();
  p.updateScrollbar();
  const lease = buffers.atlasLease;
  const device = resources.device;
  if (!lease || !buffers.cellsBuffer) return false;
  const atlasStale = lease.atlas.epoch !== buffers.glyphMap.atlasEpoch;
  const resync = buffers.needsResync || atlasStale;
  const frame = model.consumeGpuFrame({ resync });
  buffers.needsResync = false;
  const expectedCells = frame.rows * frame.cols;
  if (expectedCells > MAX_WEBGPU_SURFACE_CELLS) {
    throw new Error(`Terminal surface exceeds ${MAX_WEBGPU_SURFACE_CELLS} visible cells`);
  }
  if (buffers.prepareGlyphs(frame, atlasStale, resync, budget, p.schedule)) {
    return buffers.refreshHeldViewport(device, p.binding.rect());
  }
  const bufferReplaced = buffers.ensureCellCapacity(expectedCells, device, p.compact, p.resizeInteractionActive);
  const cellsUploaded = buffers.uploadCells(frame, bufferReplaced || resync, device);
  p.blink.blinkingCells = frame.blinkingCells;
  const glyphsChanged = buffers.uploadGlyphs(device);
  const cursor = model.cursor();
  const viewportOrigin = model.viewportOriginLine();
  p.blink.syncTextBlink();
  const searchChanged = buffers.updateSearchMask(p.search, device);
  const uniformChanged = buffers.updateScreenUniform(
    frame, cursor, viewportOrigin, device, p.blink, p.selection,
    p.theme, p.metrics, p.contrast, p.binding.rect(), p.waitingForGesture, p.benchId,
  );
  const bindingsChanged = buffers.updateBindGroup(resources);
  const redraw =
    frame.damage.kind !== "none" || cellsUploaded || glyphsChanged ||
    searchChanged || uniformChanged || bindingsChanged ||
    buffers.forcePresent || buffers.forceFullRedraw;
  if (!redraw || !buffers.bindGroup) { p.onFrame?.(); return false; }
  if (__TYLLER_BENCH__) {
    const now = performance.now();
    if (model.promptErased?.()) smoothHooks()?.blank(p.benchId, now);
    smoothHooks()?.shown(p.benchId, now, frame.cols, frame.rows);
  }
  buffers.drawCells = expectedCells;
  buffers.hasFrame = true;
  buffers.forceFullRedraw = false;
  buffers.forcePresent = false;
  return true;
}
export function buildWebGpuSurfaceStats(
  frameCount: number,
  binding: PaneBinding | null,
  gridResizeCount: number,
  deferredGridResizeCount: number,
  buffers: WebGpuSurfaceBuffers,
  model: GhosttyTerminalModelApi,
  metrics: TerminalFontMetrics,
  visible: boolean,
  documentSuspended: boolean,
  focused: boolean,
  fitQueue: TerminalFitQueue,
): WebGpuTerminalSurfaceStats {
  const retained = buffers.retainedBufferBytes;
  return {
    frames: frameCount,
    viewport: binding?.rect() ?? null,
    gridResizes: gridResizeCount,
    deferredGridResizes: deferredGridResizeCount,
    cellCompactions: buffers.cellCompactionCount,
    cellCapacity: buffers.cellCapacity,
    bufferBytes: retained,
    cpuBufferBytes: buffers.cpuBufferBytes,
    gpuBufferBytes: retained,
    canvasColorBytes: 0,
    estimatedSwapchainBytes: 0,
    cols: model.cols,
    rows: model.rows,
    scale: metrics.scale,
    deviceCellWidth: metrics.deviceCellWidth,
    deviceCellHeight: metrics.deviceCellHeight,
    visible,
    documentSuspended,
    focused,
    uploads: buffers.uploadCount,
    uploadedBytes: buffers.uploadedBytes,
    pendingGlyphs: buffers.glyphMap.pending,
    fit: fitQueue.diagnostics(),
  };
}
