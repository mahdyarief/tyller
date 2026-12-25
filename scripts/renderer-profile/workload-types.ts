import * as presentationModule from "@/core/windowPresentation";
import * as runtimeModule from "@/features/terminal/ghostty/gpu/WebGpuTerminalRuntime";
import type { WebGpuTerminalSurface } from "@/features/terminal/ghostty/gpu/WebGpuTerminalSurface";
import type { getGhosttyCoreRuntime } from "@/features/terminal/ghostty/GhosttyCoreRuntime";
import type { GhosttyTerminalModelApi } from "@/features/terminal/ghostty/GhosttyTerminalModel";
import type { TerminalGpuTheme } from "@/features/terminal/ghostty/gpu/terminalVisuals";
import type { InkAgent } from "./ink-agent";

export type LabContext = {
  core: ReturnType<typeof getGhosttyCoreRuntime>;
  host: HTMLElement;
  theme: TerminalGpuTheme;
  metrics: Parameters<typeof WebGpuTerminalSurface.create>[0]["metrics"];
  params: URLSearchParams;
  paneCount: number;
  report(phase: string, extra?: object): void;
};


export type NativeBridge = { postMessage(value: object): Promise<string> };
export type Pane = {
  model: GhosttyTerminalModelApi;
  surface: WebGpuTerminalSurface;
  timing: { calls: number; milliseconds: number };
  group: number;
};

export type Run = {
  context: LabContext;
  panes: Pane[];
  agents: InkAgent[];
  heartbeats: object[];
  syncId: number;
};

export type GcKind = "none" | "alloc" | "private" | "both";

// Renderer diagnostics hooks are read through their module namespaces so that a candidate build
// that renames or drops one still produces a report (with the field missing) instead of failing.
type Diagnostics = { reclamations: number; transitions: number } & Record<string, unknown>;
export const windowPresentationDiagnostics = (): Partial<Diagnostics> =>
  (
    (presentationModule as Record<string, unknown>).windowPresentationDiagnostics as
      | (() => Diagnostics)
      | undefined
  )?.() ?? {};
type GpuDiagnostics = { windowFocused?: boolean } & Record<string, unknown>;
export const webGpuTerminalRuntimeDiagnostics = (): GpuDiagnostics | null =>
  (
    (runtimeModule as Record<string, unknown>).webGpuTerminalRuntimeDiagnostics as
      | (() => GpuDiagnostics | null)
      | undefined
  )?.() ?? null;

export const pause = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));
export const macrotask = () =>
  new Promise<void>((resolve) => {
    const channel = new MessageChannel();
    channel.port1.onmessage = () => {
      channel.port1.close();
      resolve();
    };
    channel.port2.postMessage(0);
  });
export const number = (params: URLSearchParams, key: string, fallback: number) => {
  const value = Number(params.get(key));
  return params.has(key) && Number.isFinite(value) ? value : fallback;
};

// ---------------------------------------------------------------------------------------------
// Native bridge and sampling handshake
// ---------------------------------------------------------------------------------------------

const bridge = () =>
  (window as unknown as { webkit: { messageHandlers: { native: NativeBridge } } }).webkit
    .messageHandlers.native;

// biome-ignore lint/suspicious/noExplicitAny: native replies are JSON documents
export async function native(cmd: string, args: object = {}): Promise<any> {
  return JSON.parse(await bridge().postMessage({ cmd, ...args }));
}
