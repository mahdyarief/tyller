// @vitest-environment node

import {
  hasFullAccess,
  isRemoteWorkspace,
  type RemoteContext,
  remoteContextKey,
  remoteDraftOwner,
  setRemoteContext,
  subscribeRemoteContext,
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

it("isolates pending grants and restores the same paired draft owner", ({
  onTestFinished,
}) => {
  const paired: RemoteContext = {
    session: { id: "s1", label: "remote-a", tab: "tab-1", grantEpoch: "7" },
    grant: { app: true, tabs: false, input: false },
    documentNonce: "a".repeat(32),
  };
  const pending = {
    ...paired,
    grant: undefined as unknown as RemoteContext["grant"],
  };
  const owners: string[] = [];
  onTestFinished(subscribeRemoteContext(() => owners.push(remoteDraftOwner())));

  setRemoteContext(paired);
  const original = remoteDraftOwner();
  expect(original).toBe('["remote-a","tab-1","7",true,false,false]');
  const key = remoteContextKey();
  setRemoteContext(pending);
  const waiting = remoteDraftOwner();
  expect(isRemoteWorkspace()).toBe(true);
  expect(hasFullAccess()).toBe(false);
  expect(remoteContextKey()).not.toBe(key);
  expect(waiting).not.toBe("");
  expect(waiting).not.toBe(original);
  expect(waiting).not.toBe(
    remoteDraftOwner({
      ...paired,
      grant: { app: false, tabs: false, input: false },
    }),
  );

  setRemoteContext({ ...pending });
  setRemoteContext({
    ...pending,
    session: { ...paired.session, label: "remote-b" },
  });
  const other = remoteDraftOwner();
  expect(other).not.toBe(waiting);
  setRemoteContext(paired);
  expect(remoteDraftOwner()).toBe(original);
  expect(owners).toEqual([original, waiting, other, original]);
});
