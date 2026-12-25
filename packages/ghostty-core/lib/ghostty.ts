/**
 * TypeScript wrapper for libghostty-vt WASM API
 *
 * High-performance terminal emulation using Ghostty's battle-tested VT100 parser.
 * The key optimization is the RenderState API which provides a pre-computed
 * snapshot of all render data in a single update call.
 */

import {
  CellFlags,
  DirtyState,
  type GhosttyTerminalConfig,
  type GhosttyWasmExports,
  KeyEncoderOption,
} from './types';
import { KeyEncoder } from './keyEncoder';
import { GhosttyTerminal } from './ghosttyTerminal';

// Re-export types and split classes for convenience
export { CellFlags, DirtyState, KeyEncoderOption, KeyEncoder, GhosttyTerminal };

/**
 * Main Ghostty WASM wrapper class
 */
export class Ghostty {
  private exports: GhosttyWasmExports;
  private memory: WebAssembly.Memory;

  constructor(wasmInstance: WebAssembly.Instance) {
    this.exports = wasmInstance.exports as GhosttyWasmExports;
    this.memory = this.exports.memory;
  }

  createKeyEncoder(): KeyEncoder {
    return new KeyEncoder(this.exports);
  }

  createTerminal(
    cols: number = 80,
    rows: number = 24,
    config?: GhosttyTerminalConfig
  ): GhosttyTerminal {
    return new GhosttyTerminal(this.exports, this.memory, cols, rows, config);
  }

  getMemoryBytes(): number {
    return this.memory.buffer.byteLength;
  }

  static async load(wasmPath?: string): Promise<Ghostty> {
    const path = wasmPath ?? new URL('../ghostty-vt.wasm', import.meta.url).href;
    const response = await fetch(path);
    if (!response.ok) {
      throw new Error(`Failed to fetch Ghostty WASM: ${response.status} ${response.statusText}`);
    }
    const fallback = response.clone();
    let memory: WebAssembly.Memory | null = null;
    const imports = Ghostty.createImports(() => memory);
    try {
      const { instance } = await WebAssembly.instantiateStreaming(response, imports);
      memory = (instance.exports as GhosttyWasmExports).memory;
      return new Ghostty(instance);
    } catch {
      return Ghostty.loadBytes(await fallback.arrayBuffer());
    }
  }

  static async loadBytes(wasmBytes: ArrayBuffer): Promise<Ghostty> {
    if (wasmBytes.byteLength === 0) throw new Error('Ghostty WASM is empty');
    let memory: WebAssembly.Memory | null = null;
    const wasmModule = await WebAssembly.compile(wasmBytes);
    const wasmInstance = await WebAssembly.instantiate(
      wasmModule,
      Ghostty.createImports(() => memory)
    );
    memory = (wasmInstance.exports as GhosttyWasmExports).memory;
    return new Ghostty(wasmInstance);
  }

  private static createImports(
    getMemory: () => WebAssembly.Memory | null
  ): WebAssembly.Imports {
    return {
      env: {
        log: (ptr: number, len: number) => {
          const memory = getMemory();
          if (!memory) return;
          const bytes = new Uint8Array(memory.buffer, ptr, len);
          console.log('[ghostty-vt]', new TextDecoder().decode(bytes));
        },
      },
    };
  }
}
