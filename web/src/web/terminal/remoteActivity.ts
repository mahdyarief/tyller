import type { TerminalActivityState } from "@/features/terminal/remote";

const ESC = 27;
const BEL = 7;
const decoder = new TextDecoder();

/** Observe only live output. No replies, links, actions or desktop notifications. */
export class RemoteActivity {
  private mode: "text" | "escape" | "osc" | "ignore" | "finish" = "text";
  private bytes = new Uint8Array(2048);
  private used = 0;
  private kitty = { id: "", title: "", body: "" };

  constructor(
    private activity: TerminalActivityState,
    private attention: () => boolean,
  ) {}

  reset() {
    this.mode = "text";
    this.bytes.fill(0);
    this.used = 0;
    this.kitty = { id: "", title: "", body: "" };
    this.activity.reset();
  }

  push(data: Uint8Array) {
    if (this.mode === "text" && !data.includes(ESC) && !data.includes(BEL))
      return;
    for (const byte of data) {
      switch (this.mode) {
        case "text":
          if (byte === ESC) this.mode = "escape";
          if (byte === BEL && this.attention()) this.activity.notify("Bell");
          break;
        case "escape":
          if (byte === ESC) break;
          this.used = 0;
          this.mode = byte === 93 ? "osc" : "text";
          if ([80, 88, 94, 95].includes(byte)) this.mode = "ignore";
          break;
        case "ignore":
          if (byte === ESC) this.mode = "finish";
          break;
        case "osc":
          if (byte === ESC) this.mode = "finish";
          else if (byte === BEL) this.finish();
          else if (byte === 24 || byte === 26) this.mode = "text";
          else if (!this.used && ![48, 49, 50, 55, 57].includes(byte))
            this.used = this.bytes.length + 1;
          else if (this.used < this.bytes.length)
            this.bytes[this.used++] = byte;
          else this.used = this.bytes.length + 1;
          break;
        case "finish":
          if (byte === 92) this.finish();
          else this.mode = "text";
          break;
      }
    }
  }

  private finish() {
    this.mode = "text";
    const size = this.used;
    this.used = 0;
    if (!size || size > this.bytes.length) return;
    const osc = decoder.decode(this.bytes.subarray(0, size));
    if (/^[02];/.test(osc)) return this.activity.reportTitle(osc.slice(2));
    if (/^133;[AD](;|$)/.test(osc)) return this.activity.reportProgress("4;0");
    if (/^9;4;[0-4](;\d{0,3})?$/.test(osc))
      return this.activity.reportProgress(osc);
    if (!this.attention()) {
      this.kitty = { id: "", title: "", body: "" };
      return;
    }
    if (osc.startsWith("9;") && !/^9;\d+(;|$)/.test(osc))
      return this.activity.notify(osc.slice(2));
    if (osc.startsWith("777;notify;") && !osc.startsWith("777;notify;Terax;"))
      return this.activity.notify(osc.slice(11).replace(";", " · "));
    if (osc.startsWith("99;")) this.part(osc.slice(3));
  }

  private part(osc: string) {
    const split = osc.indexOf(";");
    if (split < 0) return;
    const meta = osc.slice(0, split).split(":");
    const field = (key: string) =>
      meta.find((v) => v.startsWith(`${key}=`))?.slice(2);
    const id = field("i") ?? "";
    const key = field("p") ?? "title";
    if (key !== "title" && key !== "body") return;
    if (id !== this.kitty.id) this.kitty = { id, title: "", body: "" };
    let text = osc.slice(split + 1);
    if (field("e") === "1") {
      try {
        text = decoder.decode(
          Uint8Array.from(atob(text), (ch) => ch.charCodeAt(0)),
        );
      } catch {
        this.kitty = { id: "", title: "", body: "" };
        return;
      }
    }
    this.kitty[key] = (this.kitty[key] + text).slice(
      0,
      key === "title" ? 256 : 1024,
    );
    if (field("d") === "0") return;
    this.activity.notify(
      [this.kitty.title, this.kitty.body].filter(Boolean).join(" · "),
    );
    this.kitty = { id: "", title: "", body: "" };
  }
}
