// @vitest-environment jsdom
import { KittyClipboard } from "@/core/oscClipboard";
import { toast } from "@/ui/toast";
import { afterEach, expect, it, vi } from "vitest";
import { clipboardOffer } from "../terminal/clipboardOffer";

const esc = (s: string) => "\x1b]5522;" + s + "\x1b\\";
const begin = esc("type=write:id=42");
const end = esc("type=wdata");
const data = (s: string) => esc("type=wdata:mime=dGV4dC9wbGFpbg==;" + s);
const encode = (s: string) => new TextEncoder().encode(s);
afterEach(() => {
  vi.restoreAllMocks();
});
it("commits one UTF-8 write across arbitrary VT and character boundaries", () => {
  const parser = new KittyClipboard();
  const write = vi.fn();
  for (const byte of encode(begin + data("5g==") + data("l6U=")))
    parser.push(Uint8Array.of(byte), write);
  expect(write).not.toHaveBeenCalled();
  parser.push(encode(end + end), write);
  expect(write).toHaveBeenCalledExactlyOnceWith("日");
});
it.each([
  esc("type=read") + data("YQ==") + end,
  begin + data("/w==") + end,
  begin + data("YQ==") + esc("type=wdata:mime=bad;YQ==") + end,
  begin + data("YQ==") + "\x1bc" + end,
  begin + data("YQ==") + "\x18" + end,
  begin + data("YQ==").repeat(4097) + end,
  begin + data("YWFh".repeat(8192)).repeat(43) + end,
])("rejects invalid or excessive writes %#", (input) => {
  const write = vi.fn();
  new KittyClipboard().push(encode(input), write);
  expect(write).not.toHaveBeenCalled();
});
it("requires a live writable pane and a trusted device action, ignoring clipboard queries", () => {
  const info = vi.spyOn(toast, "info").mockReturnValue("offer");
  let current = false;
  const offer = clipboardOffer(() => current);
  offer.osc52("c", "YQ==");
  current = true;
  offer.osc52("c", "?");
  offer.osc52("p", "YQ==");
  expect(info).not.toHaveBeenCalled();
  offer.osc52("c", "YQ==");
  expect(info).toHaveBeenCalledOnce();
  const copy = vi.fn();
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value: { writeText: copy },
  });
  const click = info.mock.calls[0]?.[1]?.action?.onClick;
  click?.(new MouseEvent("click"));
  current = false;
  click?.({ isTrusted: true } as MouseEvent);
  expect(copy).not.toHaveBeenCalled();
  current = true;
  click?.({ isTrusted: true } as MouseEvent);
  expect(copy).toHaveBeenCalledExactlyOnceWith("a");
  Reflect.deleteProperty(navigator, "clipboard");
});
