// @vitest-environment node

import {
  hasFullAccess,
  type RemoteContext,
  setRemoteContext,
} from "@/core/remoteWorkspace";
import { afterEach, describe, expect, it } from "vitest";

afterEach(() => setRemoteContext(null));

describe("hasFullAccess", () => {
  it("needs a context whose grant allows input, tabs and app", () => {
    expect(hasFullAccess()).toBe(false);
    const context: RemoteContext = {
      session: { id: "s1", label: "remote-1" },
      grant: { input: true, tabs: true, app: true },
      documentNonce: "a".repeat(32),
    };
    setRemoteContext(context);
    expect(hasFullAccess()).toBe(true);
    setRemoteContext({
      ...context,
      grant: { input: true, tabs: false, app: true },
    });
    expect(hasFullAccess()).toBe(false);
    setRemoteContext({
      ...context,
      grant: { input: true, tabs: true } as unknown as RemoteContext["grant"],
    });
    expect(hasFullAccess()).toBe(false);
    setRemoteContext({
      ...context,
      grant: undefined as unknown as RemoteContext["grant"],
    });
    expect(hasFullAccess()).toBe(false);
  });
});
