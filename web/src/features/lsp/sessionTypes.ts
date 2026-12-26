import type { LspCustomServer } from "@/core/commands";
import type { Extension } from "@codemirror/state";
import type { TyllerLspClient } from "@/features/lsp/lib/client";
import type { LspPreset } from "@/core/lspPresets";
import type { Transport } from "codemirror-languageserver";

export type LspSpawnConfig = {
  command: string;
  args: string[];
  root: string;
  presetId?: string;
  sessionSlot?: number;
  env?: Record<string, string>;
  maxMemoryMb?: number;
};

export type LspExitInfo = {
  code: number | null;
  stderrTail: string;
  reason: string | null;
};

export interface LspTransport extends Transport {
  exitInfo: LspExitInfo | null;
  start(config: LspSpawnConfig): Promise<void>;
  stop(): Promise<void>;
}

type LspSessionStatus = "starting" | "running" | "error";

export type LspRuntimeSession = {
  key: string;
  presetId: string;
  root: string;
  status: LspSessionStatus;
};

export type Platform = {
  isLocal(): boolean;
  preferences(): {
    lspActivation: Record<string, "enabled" | "dismissed">;
    lspCustomServers: LspCustomServer[];
  };
  detectBinary(command: string, force?: boolean): Promise<string | null>;
  resolveRoot(path: string, markers: string[]): Promise<string | null>;
  hostPid(): Promise<number>;
  transport(): Promise<LspTransport>;
  reportError(title: string, options: { description: string }): void;
  runtime: {
    upsertSession(session: LspRuntimeSession): void;
    removeSession(key: string, presetId: string): void;
    removeSessionQuiet(key: string): void;
    bumpGeneration(presetId: string): void;
    setFailed(presetId: string, reason: string): void;
    clearFailed(presetId: string): void;
  };
};

export type LspDocHandle = {
  extension: Extension;
  saved: () => void;
  release: () => void;
};

export const IDLE_SHUTDOWN_MS = 3 * 60 * 1000;

export const CRASH_WINDOW_MS = 5 * 60 * 1000;

export const MAX_CRASHES = 3;

export const SHUTDOWN_TIMEOUT_MS = 2000;

export const MAX_SESSIONS_PER_PRESET = 4;

export const CRASH_COOLDOWN_MS = [2_000, 10_000, 30_000];

export const EVICTION_MIN_AGE_MS = 10_000;

export type Managed = {
  key: string;
  slot: number;
  preset: LspPreset;
  root: string;
  client: TyllerLspClient;
  transport: LspTransport;
  refs: Map<string, { tabId: number; count: number }>;
  idleTimer: ReturnType<typeof setTimeout> | null;
  closing: boolean;
  suppressRetry?: boolean;
  closePromise?: Promise<void>;
  bornAt: number;
};

export type Starting = {
  presetId: string;
  slot: number;
  cancelled: boolean;
  promise: Promise<Managed | null>;
};

export function basename(path: string): string {
  return path.split(/[\\/]/).pop() ?? path;
}

export function firstLine(text: string): string {
  return text.trim().split(/[\r\n]/, 1)[0].slice(0, 300);
}
