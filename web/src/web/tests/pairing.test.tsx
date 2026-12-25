// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import { flush } from "solid-js";
import { PairingScreen, normalizePairingCode, isCompletePairingCode } from "../PairingScreen";

const read = (p: string) => readFileSync(p, "utf8");

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

function mockPairFetch() {
  const fn = vi.fn(async () => ({
    ok: true,
    status: 200,
    json: async () => ({ id: "d1", name: "phone", grant: {} }),
    text: async () => "",
  }) as Response);
  vi.stubGlobal("fetch", fn);
  return fn;
}

describe("normalizePairingCode (server alphabet A-Z2-9, no I/O/0/1, len 6)", () => {
  it("preserves mixed alphanumeric codes and uppercases", () => {
    expect(normalizePairingCode("ab39xk")).toBe("AB39XK");
    expect(normalizePairingCode("A B-3 9xK")).toBe("AB39XK");
  });
  it("drops confusable characters the server never issues", () => {
    expect(normalizePairingCode("iIo01")).toBe(""); // I, O, 0, 1 all excluded
    expect(normalizePairingCode("a1b0")).toBe("AB");
  });
  it("caps at 6 and validates completeness", () => {
    expect(normalizePairingCode("ABCDEFGH")).toBe("ABCDEF");
    expect(isCompletePairingCode("ab39xk")).toBe(true);
    expect(isCompletePairingCode("AB39X")).toBe(false);
    expect(isCompletePairingCode("")).toBe(false);
  });
});

describe("PairingScreen mixed alphanumeric flow", () => {
  it("enables Connect for a 6-char mixed code and sends it intact", async () => {
    const fn = mockPairFetch();
    const onPaired = vi.fn();
    render(() => <PairingScreen onPaired={onPaired} />);
    const input = screen.getByPlaceholderText("ABC234") as HTMLInputElement;
    const button = screen.getByRole("button", { name: "Connect" }) as HTMLButtonElement;
    expect(button.disabled).toBe(true);

    fireEvent.input(input, { target: { value: "ab39xk" } });
    flush();
    expect(input.value).toBe("AB39XK");
    expect(button.disabled).toBe(false);

    fireEvent.click(button);
    flush();
    // pairDevice posts {code, deviceName} to /api/pair.
    expect(fn).toHaveBeenCalledTimes(1);
    const [url, init] = fn.mock.calls[0] as unknown as [string, RequestInit];
    expect(url).toBe("/api/pair");
    expect(JSON.parse(String(init.body)).code).toBe("AB39XK");
  });

  it("keeps Connect disabled below 6 alphabet characters", () => {
    mockPairFetch();
    render(() => <PairingScreen onPaired={vi.fn()} />);
    const input = screen.getByPlaceholderText("ABC234") as HTMLInputElement;
    const button = screen.getByRole("button", { name: "Connect" }) as HTMLButtonElement;
    fireEvent.input(input, { target: { value: "AB39X" } });
    flush();
    expect(button.disabled).toBe(true);
    // Letters-only input must count too (the old digit strip failed here).
    fireEvent.input(input, { target: { value: "ABCDEZ" } });
    flush();
    expect(input.value).toBe("ABCDEZ");
    expect(button.disabled).toBe(false);
  });
});

describe("web remote stylesheet wiring (no broken /src/app/index.css)", () => {
  it("web-index.html has no dead stylesheet link and web entry imports real CSS", () => {
    const html = read("web/web-index.html");
    expect(html).not.toContain("/src/app/index.css");
    expect(html).toContain("/src/web/main.tsx");
    const main = read("web/src/web/main.tsx");
    expect(main).toContain("web.css");
    const sheet = read("web/src/web/web.css");
    expect(sheet).toContain("globals.css");
    expect(sheet).toContain("min-height: 36px");
    expect(sheet).not.toContain("min-height: 44px");
    const index = read("web/web-index.html");
    expect(index).not.toContain("min-height: 44px");
  });
});
