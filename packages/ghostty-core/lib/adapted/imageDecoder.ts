import { Unzlib } from "fflate";
import type { MemoryHolder } from "./wasmModule";

const LIMIT = 2 * 1024 * 1024;

function check(valid: boolean): asserts valid {
  if (!valid) throw new Error("Invalid terminal image");
}

function inflate(bytes: Uint8Array, max: number) {
  check(bytes.length >= 6);
  let size = 0;
  const parts: Uint8Array[] = [];
  const stream = new Unzlib((chunk) => {
    size += chunk.length;
    check(size <= max);
    if (chunk.length) parts.push(chunk);
  });
  // Bound work between callbacks even for a long run of identical pixels.
  let offset = 0;
  for (; offset + 1024 + 4 < bytes.length; offset += 1024)
    stream.push(bytes.subarray(offset, offset + 1024));
  stream.push(bytes.subarray(offset), true);
  const result = new Uint8Array(size);
  let at = 0, a = 1, b = 0;
  for (const chunk of parts) {
    result.set(chunk, at);
    at += chunk.length;
    for (const value of chunk) {
      a = (a + value) % 65521;
      b = (b + a) % 65521;
    }
  }
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.length);
  check(view.getUint32(bytes.length - 4) === b * 65536 + a);
  return result;
}

function paeth(a: number, b: number, c: number) {
  const x = Math.abs(b - c);
  const y = Math.abs(a - c);
  const z = Math.abs(a + b - 2 * c);
  if (x <= y && x <= z) return a;
  return y <= z ? b : c;
}

function png(bytes: Uint8Array) {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.length);
  const word = (at: number) => view.getUint32(at);
  check(word(0) === 0x89504e47 && word(4) === 0x0d0a1a0a);
  const width = word(16), height = word(20);
  check(width > 0 && height > 0 && width <= 8192 && height <= 8192 && width * height * 4 <= LIMIT);
  check(word(8) === 13 && word(12) === 0x49484452 && bytes[24] === 8);
  check((bytes[25] === 2 || bytes[25] === 6) && !bytes[26] && !bytes[27] && !bytes[28]);
  const channels = bytes[25] === 2 ? 3 : 4;
  const packed = new Uint8Array(bytes.length);
  let length = 0, ended = false;
  for (let at = 8; at < bytes.length;) {
    const size = word(at), tag = word(at + 4), end = at + 8 + size;
    check(end + 4 <= bytes.length);
    let crc = -1;
    for (let i = at + 4; i < end; i++) {
      crc ^= bytes[i];
      for (let bit = 0; bit < 8; bit++) crc = (crc >>> 1) ^ ((crc & 1) * 0xedb88320);
    }
    check((~crc >>> 0) === word(end));
    if (tag === 0x49444154) {
      packed.set(bytes.subarray(at + 8, end), length);
      length += size;
    } else if (tag === 0x49454e44) {
      ended = size === 0 && end + 4 === bytes.length;
      break;
    } else if (at !== 8 && tag !== 0x504c5445) {
      check(!!(tag & 0x20000000) && tag !== 0x6163544c && tag !== 0x74524e53);
    }
    at = end + 4;
  }
  check(ended && length > 0);
  const stride = width * channels + 1;
  const rows = inflate(packed.subarray(0, length), stride * height);
  check(rows.length === stride * height);
  const pixels = new Uint8Array(width * height * 4);
  let dst = 0;
  for (let row = 0; row < rows.length; row += stride) {
    const filter = rows[row];
    check(filter <= 4);
    for (let x = 1; x < stride; x++) {
      const i = row + x;
      const a = x > channels ? rows[i - channels] : 0;
      const b = row ? rows[i - stride] : 0;
      const c = row && x > channels ? rows[i - stride - channels] : 0;
      switch (filter) {
        case 1: rows[i] += a; break;
        case 2: rows[i] += b; break;
        case 3: rows[i] += (a + b) >> 1; break;
        case 4: rows[i] += paeth(a, b, c); break;
      }
      pixels[dst++] = rows[i];
      if (channels === 3 && x % 3 === 0) pixels[dst++] = 255;
    }
  }
  return { width, height, pixels };
}

export function imageDecoder(holder: MemoryHolder) {
  return (ptr: number, len: number, isPng: number, zlib: number, info: number) => {
    try {
      const memory = holder.current;
      if (!memory || !holder.allocate || !len || len > LIMIT) return 0;
      const input = new Uint8Array(memory.buffer, ptr, len);
      const data = zlib ? inflate(input, LIMIT) : input;
      const image = isPng ? png(data) : null;
      const pixels = image?.pixels ?? data;
      if (!pixels.length || pixels.length > LIMIT) return 0;
      const dest = holder.allocate(pixels.length);
      if (!dest) return 0;
      // Allocation can grow memory, invalidating all input views.
      new Uint8Array(memory.buffer, dest, pixels.length).set(pixels);
      const meta = new Uint32Array(memory.buffer, info, 3);
      if (image) {
        meta[0] = image.width;
        meta[1] = image.height;
      }
      meta[2] = pixels.length;
      return dest;
    } catch {
      return 0;
    }
  };
}
