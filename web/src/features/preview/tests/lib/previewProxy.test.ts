// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import {
  isAllowedPreviewUrl,
  remoteProxyUrl,
} from "../../lib/previewUrl";

describe("remoteProxyUrl", () => {
  afterEach(() => {
    delete (globalThis as { __TYLLER_REMOTE__?: boolean }).__TYLLER_REMOTE__;
  });

  it("returns the raw url in native runtime", () => {
    expect(remoteProxyUrl("http://localhost:5173/login")).toBe(
      "http://localhost:5173/login",
    );
  });

  it("rewrites localhost to /proxy in remote runtime", () => {
    (globalThis as { __TYLLER_REMOTE__?: boolean }).__TYLLER_REMOTE__ = true;
    expect(remoteProxyUrl("http://localhost:5173/login?q=1#h")).toBe(
      "/proxy/5173/login?q=1#h",
    );
  });

  it("leaves non-loopback urls untouched in remote runtime", () => {
    (globalThis as { __TYLLER_REMOTE__?: boolean }).__TYLLER_REMOTE__ = true;
    expect(remoteProxyUrl("https://example.com/x")).toBe(
      "https://example.com/x",
    );
  });
});

describe("isAllowedPreviewUrl /proxy", () => {
  afterEach(() => {
    delete (globalThis as { __TYLLER_REMOTE__?: boolean }).__TYLLER_REMOTE__;
  });

  it("rejects /proxy in native runtime", () => {
    expect(isAllowedPreviewUrl("/proxy/5173/")).toBe(false);
  });

  it("accepts /proxy in remote runtime", () => {
    (globalThis as { __TYLLER_REMOTE__?: boolean }).__TYLLER_REMOTE__ = true;
    expect(isAllowedPreviewUrl("/proxy/5173/")).toBe(true);
  });
});
