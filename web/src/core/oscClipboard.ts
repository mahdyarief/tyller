const MAX_OSC52_CLIPBOARD_BYTES = 1024 * 1024;

export function parseOsc52Clipboard(data: string): string | null {
  const parts = data.split(";");
  if (parts.length < 2) return null;
  const selection = parts[0] || "c";
  if (!selection.includes("c")) return null;
  const encoded = parts.slice(1).join(";");
  if (!encoded || encoded === "?") return null;
  if (encoded.length > Math.ceil((MAX_OSC52_CLIPBOARD_BYTES * 4) / 3) + 4) {
    return null;
  }
  const compact = encoded.replace(/\s/g, "");
  if (!/^[A-Za-z0-9+/]*={0,2}$/.test(compact)) return null;

  try {
    const bytes = Uint8Array.from(atob(compact), (c) => c.charCodeAt(0));
    if (bytes.byteLength > MAX_OSC52_CLIPBOARD_BYTES) return null;
    return new TextDecoder("utf-8", { fatal: true }).decode(bytes);
  } catch {
    return null;
  }
}

/** Adapted VT does not expose Kitty clipboard events. Accept only a
 * standard text transfer, committed by the final empty wdata. Never
 * answer queries or claim success on behalf of the native PTY host. */
export class KittyClipboard {
  private state: "ground" | "esc" | "osc" | "end" | "skip" | "skipEnd" =
    "ground";
  private command = "";
  private chunks: string[] | null = null;
  private size = 0;
  private readonly decoder = new TextDecoder("utf-8", { fatal: true });

  reset() {
    this.state = "ground";
    this.command = "";
    this.chunks = null;
    this.size = 0;
  }

  push(bytes: Uint8Array, write: (value: string) => void) {
    if (this.state === "ground" && !this.chunks && !bytes.includes(27)) return;
    for (let i = 0; i < bytes.length; i++) {
      const byte = bytes[i];
      if (byte === 24 || byte === 26) {
        this.reset();
        continue;
      }
      switch (this.state) {
        case "ground":
          if (byte === 27) this.state = "esc";
          break;
        case "esc":
          if (byte === 93) this.state = "osc";
          else if (byte === 80 || byte === 95 || byte === 94 || byte === 88)
            this.state = "skip";
          else if (byte !== 27) this.reset();
          break;
        case "skip":
          if (byte === 27) this.state = "skipEnd";
          break;
        case "skipEnd":
          this.state = byte === 92 ? "ground" : "skip";
          break;
        case "end":
          if (byte === 92) this.finish(write);
          else this.reset();
          break;
        case "osc":
          if (byte === 27) this.state = "end";
          else if (byte === 7) this.finish(write);
          else if (this.command.length < 65536)
            this.command += String.fromCharCode(byte);
          else {
            this.reset();
            this.state = "skip";
          }
          break;
      }
    }
  }

  private finish(write: (value: string) => void) {
    const command = this.command;
    this.state = "ground";
    this.command = "";
    if (!command.startsWith("5522;")) return;
    if (/^5522;type=write(:id=[a-zA-Z0-9_-]{1,128})?$/.test(command)) {
      this.chunks = [];
      this.size = 0;
      return;
    }
    if (!this.chunks) return;
    if (command === "5522;type=wdata") {
      const binary = this.chunks.join("");
      this.reset();
      if (!binary) return;
      let text: string;
      try {
        text = this.decoder.decode(
          Uint8Array.from(binary, (c) => c.charCodeAt(0)),
        );
      } catch {
        return;
      }
      if (text) write(text);
      return;
    }
    const data =
      /^5522;type=wdata:mime=(?:dGV4dC9wbGFpbg==|dGV4dC9wbGFpbjtjaGFyc2V0PXV0Zi04);([a-zA-Z0-9+/]+={0,2})$/.exec(
        command,
      );
    if (!data || this.chunks.length >= 4096) {
      this.reset();
      return;
    }
    try {
      const chunk = atob(data[1]);
      this.size += chunk.length;
      if (this.size > MAX_OSC52_CLIPBOARD_BYTES) this.reset();
      else this.chunks.push(chunk);
    } catch {
      this.reset();
    }
  }
}
