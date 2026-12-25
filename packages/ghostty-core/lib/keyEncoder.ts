import {
  KeyEncoderOption,
  type GhosttyWasmExports,
  type KeyEvent,
  type KittyKeyFlags,
} from './types';
import { nextPowerOfTwo } from './terminalEventDecoder';

/**
 * Key Encoder - converts keyboard events into terminal escape sequences
 */
export class KeyEncoder {
  private exports: GhosttyWasmExports;
  private encoder: number = 0;
  private event: number = 0;
  private outputBufferPtr: number = 0;
  private readonly outputBufferSize = 64;
  private writtenPtr: number = 0;
  private optionPtr: number = 0;
  private utf8BufferPtr: number = 0;
  private utf8BufferSize: number = 0;
  private readonly textEncoder = new TextEncoder();

  constructor(exports: GhosttyWasmExports) {
    this.exports = exports;
    const encoderPtrPtr = this.exports.ghostty_wasm_alloc_opaque();
    try {
      const result = this.exports.ghostty_key_encoder_new(0, encoderPtrPtr);
      if (result !== 0) throw new Error(`Failed to create key encoder: ${result}`);
      this.encoder = new DataView(this.exports.memory.buffer).getUint32(
        encoderPtrPtr,
        true
      );
    } finally {
      this.exports.ghostty_wasm_free_opaque(encoderPtrPtr);
    }

    try {
      const eventPtrPtr = this.exports.ghostty_wasm_alloc_opaque();
      try {
        const result = this.exports.ghostty_key_event_new(0, eventPtrPtr);
        if (result !== 0) throw new Error(`Failed to create key event: ${result}`);
        this.event = new DataView(this.exports.memory.buffer).getUint32(
          eventPtrPtr,
          true
        );
      } finally {
        this.exports.ghostty_wasm_free_opaque(eventPtrPtr);
      }
      this.outputBufferPtr = this.exports.ghostty_wasm_alloc_u8_array(
        this.outputBufferSize
      );
      this.writtenPtr = this.exports.ghostty_wasm_alloc_usize();
      this.optionPtr = this.exports.ghostty_wasm_alloc_u8();
      if (!this.outputBufferPtr || !this.writtenPtr || !this.optionPtr) {
        throw new Error('Failed to allocate key encoder buffers');
      }
    } catch (error) {
      this.dispose();
      throw error;
    }
  }

  setOption(option: KeyEncoderOption, value: boolean | number): void {
    const view = new DataView(this.exports.memory.buffer);
    view.setUint8(
      this.optionPtr,
      typeof value === 'boolean' ? (value ? 1 : 0) : value
    );
    this.exports.ghostty_key_encoder_setopt(this.encoder, option, this.optionPtr);
  }

  setKittyFlags(flags: KittyKeyFlags): void {
    this.setOption(KeyEncoderOption.KITTY_KEYBOARD_FLAGS, flags);
  }

  encode(event: KeyEvent): Uint8Array {
    if (!this.encoder || !this.event) throw new Error('Key encoder has been disposed');
    this.exports.ghostty_key_event_set_action(this.event, event.action);
    this.exports.ghostty_key_event_set_key(this.event, event.key);
    this.exports.ghostty_key_event_set_mods(this.event, event.mods);

    if (event.utf8) {
      const utf8Bytes = this.textEncoder.encode(event.utf8);
      this.ensureUtf8Buffer(utf8Bytes.length);
      new Uint8Array(this.exports.memory.buffer, this.utf8BufferPtr, utf8Bytes.length).set(
        utf8Bytes
      );
      this.exports.ghostty_key_event_set_utf8(
        this.event,
        this.utf8BufferPtr,
        utf8Bytes.length
      );
    } else {
      this.exports.ghostty_key_event_set_utf8(this.event, 0, 0);
    }

    const encodeResult = this.exports.ghostty_key_encoder_encode(
      this.encoder,
      this.event,
      this.outputBufferPtr,
      this.outputBufferSize,
      this.writtenPtr
    );

    if (encodeResult !== 0) {
      throw new Error(`Failed to encode key: ${encodeResult}`);
    }

    const bytesWritten = new DataView(this.exports.memory.buffer).getUint32(
      this.writtenPtr,
      true
    );
    return new Uint8Array(
      this.exports.memory.buffer,
      this.outputBufferPtr,
      bytesWritten
    ).slice();
  }

  dispose(): void {
    if (this.utf8BufferPtr) {
      this.exports.ghostty_wasm_free_u8_array(
        this.utf8BufferPtr,
        this.utf8BufferSize
      );
      this.utf8BufferPtr = 0;
      this.utf8BufferSize = 0;
    }
    if (this.optionPtr) {
      this.exports.ghostty_wasm_free_u8(this.optionPtr);
      this.optionPtr = 0;
    }
    if (this.writtenPtr) {
      this.exports.ghostty_wasm_free_usize(this.writtenPtr);
      this.writtenPtr = 0;
    }
    if (this.outputBufferPtr) {
      this.exports.ghostty_wasm_free_u8_array(
        this.outputBufferPtr,
        this.outputBufferSize
      );
      this.outputBufferPtr = 0;
    }
    if (this.event) {
      this.exports.ghostty_key_event_free(this.event);
      this.event = 0;
    }
    if (this.encoder) {
      this.exports.ghostty_key_encoder_free(this.encoder);
      this.encoder = 0;
    }
  }

  private ensureUtf8Buffer(bytes: number): void {
    if (bytes <= this.utf8BufferSize) return;
    if (this.utf8BufferPtr) {
      this.exports.ghostty_wasm_free_u8_array(
        this.utf8BufferPtr,
        this.utf8BufferSize
      );
    }
    this.utf8BufferSize = nextPowerOfTwo(bytes);
    this.utf8BufferPtr = this.exports.ghostty_wasm_alloc_u8_array(
      this.utf8BufferSize
    );
    if (!this.utf8BufferPtr) throw new Error('Failed to allocate key input buffer');
  }
}
