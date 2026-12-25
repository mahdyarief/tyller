import type {
  TyllerGhosttyLoadOptions,
  TyllerGhosttyMemoryStats,
  TyllerGhosttyTerminalOptions,
  TyllerGhosttyWasmExports,
} from "./types";
import { validateDimensions } from "./wasmDecoders";
import {
  type MemoryHolder,
  RECLAIM_DELAY_MS,
  compileBytes,
  createImports,
  defaultInstantiate,
  detachMemoryViews,
  hintGarbageCollection,
  requiredExports,
  unrefTimer,
} from "./wasmModule";
import { TyllerGhosttyTerminal } from "./TyllerGhosttyTerminal";

export {
  ADAPTED_GHOSTTY_COMMIT,
  ADAPTED_GHOSTTY_SCALAR_WASM_SHA256,
  ADAPTED_GHOSTTY_WASM_SHA256,
  ADAPTED_RESTTY_COMMIT,
  supportsWasmSimd,
} from "./wasmModule";
export { TyllerGhosttyTerminal } from "./TyllerGhosttyTerminal";

/**
 * A compiled Ghostty module. The module is compiled once and every terminal
 * gets its own instance, hence its own linear memory: WebAssembly memory can
 * grow but never shrink, so a private memory is the only way a closed terminal
 * returns its scrollback to the operating system. Instantiating the compiled
 * module is synchronous and takes about a millisecond or less.
 */
export class TyllerGhostty {
  private readonly live = new Set<TyllerGhosttyInstance>();
  private created = 0;
  private reclaimBytes = 0;
  private reclaimTimer: ReturnType<typeof setTimeout> | null = null;

  private constructor(
    private readonly module: WebAssembly.Module,
    private readonly options: TyllerGhosttyLoadOptions,
  ) {}

  static async load(
    wasmPath?: string,
    options: TyllerGhosttyLoadOptions = {},
  ): Promise<TyllerGhostty> {
    const path =
      wasmPath ?? (supportsWasmSimd()
        ? new URL("../../adapted/ghostty-vt.wasm", import.meta.url).href
        : new URL("../../adapted/ghostty-vt-scalar.wasm", import.meta.url).href);
    const response = await fetch(path);
    if (!response.ok) {
      throw new Error(
        `Failed to fetch adapted Ghostty WASM: ${response.status} ${response.statusText}`,
      );
    }

    const fallback = response.clone();
    let module: WebAssembly.Module;
    try {
      module = await WebAssembly.compileStreaming(response);
    } catch {
      module = await compileBytes(await fallback.arrayBuffer());
    }
    return TyllerGhostty.fromModule(module, options);
  }

  static async loadBytes(
    bytes: ArrayBuffer,
    options: TyllerGhosttyLoadOptions = {},
  ): Promise<TyllerGhostty> {
    return TyllerGhostty.fromModule(await compileBytes(bytes), options);
  }

  static fromModule(
    module: WebAssembly.Module,
    options: TyllerGhosttyLoadOptions = {},
  ): TyllerGhostty {
    const available = new Set(
      WebAssembly.Module.exports(module).map((entry) => entry.name),
    );
    for (const name of requiredExports) {
      if (!available.has(name)) {
        throw new Error(`Missing adapted Ghostty WASM export: ${name}`);
      }
    }
    return new TyllerGhostty(module, options);
  }

  /** The shared compiled module that every instance is created from. */
  get compiledModule(): WebAssembly.Module {
    return this.module;
  }

  /**
   * A fresh instance with its own linear memory and no terminal. Dispose it to
   * drop the memory; terminals created on it share that memory.
   */
  instantiate(): TyllerGhosttyInstance {
    const holder: MemoryHolder = { current: null };
    const instantiate = this.options.instantiate ?? defaultInstantiate;
    const raw = instantiate(this.module, createImports(holder, this.options));
    const exports = raw.exports as TyllerGhosttyWasmExports;
    if (!(exports.memory instanceof WebAssembly.Memory)) {
      throw new Error("Adapted Ghostty WASM does not export its memory");
    }
    holder.current = exports.memory;
    const instance = new TyllerGhosttyInstance(this, exports, holder);
    this.live.add(instance);
    this.created += 1;
    return instance;
  }

  /**
   * A terminal in a private instance. Disposing the terminal disposes the
   * instance, so nothing of it survives once the caller drops its references.
   */
  createTerminal(
    cols: number,
    rows: number,
    options: TyllerGhosttyTerminalOptions = {},
  ): TyllerGhosttyTerminal {
    validateDimensions(cols, rows);
    const instance = this.instantiate();
    try {
      return new TyllerGhosttyTerminal(instance, cols, rows, options, true);
    } catch (error) {
      instance.dispose();
      throw error;
    }
  }

  /** Linear memory of every live instance, in bytes. */
  getMemoryBytes(): number {
    let total = 0;
    for (const instance of this.live) total += instance.memoryBytes;
    return total;
  }

  memoryStats(): TyllerGhosttyMemoryStats {
    const instanceBytes: number[] = [];
    let totalBytes = 0;
    for (const instance of this.live) {
      const bytes = instance.memoryBytes;
      instanceBytes.push(bytes);
      totalBytes += bytes;
    }
    return {
      instanceCount: instanceBytes.length,
      totalBytes,
      instanceBytes,
      instancesCreated: this.created,
    };
  }

  /** @internal Called by `TyllerGhosttyInstance.dispose`. */
  releaseInstance(instance: TyllerGhosttyInstance, bytes: number): void {
    this.live.delete(instance);
    this.scheduleReclaim(bytes);
  }

  private scheduleReclaim(bytes: number): void {
    const reclaim =
      this.options.reclaim === undefined
        ? hintGarbageCollection
        : this.options.reclaim;
    if (reclaim === null || bytes <= 0) return;
    this.reclaimBytes += bytes;
    if (this.reclaimTimer !== null) return;
    this.reclaimTimer = setTimeout(() => {
      const pending = this.reclaimBytes;
      this.reclaimBytes = 0;
      this.reclaimTimer = null;
      reclaim(pending);
    }, this.options.reclaimDelayMs ?? RECLAIM_DELAY_MS);
    unrefTimer(this.reclaimTimer);
  }
}

/**
 * One WebAssembly instance and its linear memory. Dropping every reference to
 * a disposed instance lets the engine free the memory.
 */
export class TyllerGhosttyInstance {
  private liveExports: TyllerGhosttyWasmExports | null;
  private owner: TyllerGhostty | null;
  private holder: MemoryHolder | null;
  private readonly terminals = new Set<TyllerGhosttyTerminal>();

  constructor(
    owner: TyllerGhostty,
    exports: TyllerGhosttyWasmExports,
    holder: MemoryHolder,
  ) {
    this.owner = owner;
    this.liveExports = exports;
    this.holder = holder;
  }

  get disposed(): boolean {
    return this.liveExports === null;
  }

  get exports(): TyllerGhosttyWasmExports {
    if (!this.liveExports) {
      throw new Error("Adapted Ghostty instance has been disposed");
    }
    return this.liveExports;
  }

  /** `memory.buffer.byteLength`, or 0 once disposed. */
  get memoryBytes(): number {
    return this.liveExports ? this.liveExports.memory.buffer.byteLength : 0;
  }

  /** A terminal that shares this instance's linear memory. */
  createTerminal(
    cols: number,
    rows: number,
    options: TyllerGhosttyTerminalOptions = {},
  ): TyllerGhosttyTerminal {
    return new TyllerGhosttyTerminal(this, cols, rows, options, false);
  }

  /** @internal */
  register(terminal: TyllerGhosttyTerminal): void {
    this.terminals.add(terminal);
  }

  /** @internal */
  forget(terminal: TyllerGhosttyTerminal): void {
    this.terminals.delete(terminal);
  }

  /**
   * Invalidates every terminal of the instance and drops its memory. No WASM
   * code runs: the whole linear memory is released at once. Views that outlive
   * the instance are detached and read as empty, but V8 keeps a memory alive
   * while any view of it exists, so callers must not retain them.
   */
  dispose(): void {
    const exports = this.liveExports;
    if (!exports) return;
    const bytes = exports.memory.buffer.byteLength;
    this.liveExports = null;
    for (const terminal of [...this.terminals]) terminal.invalidate();
    this.terminals.clear();
    if (this.holder) this.holder.current = null;
    this.holder = null;
    detachMemoryViews(exports.memory);
    this.owner?.releaseInstance(this, bytes);
    this.owner = null;
  }
}
