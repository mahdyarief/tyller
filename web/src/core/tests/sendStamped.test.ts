import type { Stamp } from "@/core/bindings";
import { commands, setRenderedWorkspaceStamp } from "@/core/commands";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const send = vi.hoisted(() => vi.fn());
vi.mock("@/core/bindings", () => ({ commands: { workspaceCommand: send } }));

const at = (rev: string) => ({ bootId: "boot", rev }) as Stamp;
const focus = { kind: "focusTab", tabId: 1 } as const;

beforeEach(() => {
  send.mockReset();
  setRenderedWorkspaceStamp(at("1"));
});
afterEach(() => vi.useRealTimers());

it.each([
  { code: "stale_revision", message: "base rev is stale", version: 0 },
  'RevisionConflict: stale base; current stamp is {"rev":"2"}',
])("sends a refused action again under the newer revision", async (refusal) => {
  send.mockImplementation(async (_command: unknown, base: Stamp) => {
    if (base.rev === "2") return 7;
    setTimeout(() => setRenderedWorkspaceStamp(at("2")), 30);
    throw refusal;
  });
  await expect(commands.workspaceCommand(focus)).resolves.toBe(7);
  expect(send).toHaveBeenCalledTimes(2);
});

it("does not repeat an action that failed for another reason", async () => {
  send.mockRejectedValue("LastTab");
  await expect(commands.workspaceCommand(focus)).rejects.toBe("LastTab");
  expect(send).toHaveBeenCalledTimes(1);
});

it("leaves the conflict to a caller that gave its own revision", async () => {
  send.mockRejectedValue({ code: "stale_revision" });
  await expect(commands.workspaceCommand(focus, at("1"))).rejects.toEqual({
    code: "stale_revision",
  });
  expect(send).toHaveBeenCalledTimes(1);
});

it("reports the refusal when no newer revision arrives", async () => {
  vi.useFakeTimers();
  send.mockRejectedValue({ code: "stale_revision" });
  const result = expect(commands.workspaceCommand(focus)).rejects.toEqual({
    code: "stale_revision",
  });
  await vi.dynamicImportSettled();
  await vi.runAllTimersAsync();
  await result;
  expect(send).toHaveBeenCalledTimes(1);
});

it("sends a newer action only after the refused one was sent again", async () => {
  const landed: string[] = [];
  send.mockImplementation(async (command: { tabId: number }, base: Stamp) => {
    if (base.rev === "1") {
      setTimeout(() => setRenderedWorkspaceStamp(at("2")), 10);
      throw { code: "stale_revision" };
    }
    landed.push(`tab${command.tabId}`);
  });
  await Promise.all([
    commands.workspaceCommand(focus),
    commands.workspaceCommand({ kind: "focusTab", tabId: 2 }),
  ]);
  expect(landed).toEqual(["tab1", "tab2"]);
});

it("never sends a tab action again to a host that restarted", async () => {
  send.mockImplementation(async () => {
    setTimeout(
      () => setRenderedWorkspaceStamp({ bootId: "next", rev: "1" } as Stamp),
      10,
    );
    throw { code: "stale_revision", message: "base boot changed" };
  });
  await expect(commands.workspaceCommand(focus)).rejects.toMatchObject({
    code: "tab_gone",
  });
  expect(send).toHaveBeenCalledTimes(1);
});

it("sends a Space action again after a restart, as Space ids stay", async () => {
  send.mockImplementation(async (_command: unknown, base: Stamp) => {
    if (base.bootId === "next") return null;
    setTimeout(
      () => setRenderedWorkspaceStamp({ bootId: "next", rev: "1" } as Stamp),
      10,
    );
    throw { code: "stale_revision" };
  });
  await commands.workspaceCommand({ kind: "switchSpace", spaceId: "a" });
  expect(send).toHaveBeenCalledTimes(2);
});

it("retries when the live stamp changes in place", async () => {
  const live = { bootId: "boot", rev: "1" };
  setRenderedWorkspaceStamp(live as Stamp);
  send.mockImplementationOnce(async () => {
    live.rev = "2";
    throw { code: "stale_revision" };
  });
  await commands.workspaceCommand(focus);
  expect(send).toHaveBeenCalledTimes(2);
});

it("treats the tab as gone when a restarted host does not know this page", async () => {
  const lost = { code: "not_found", message: "Session not found." };
  send.mockRejectedValue(lost);
  for (const base of [undefined, at("1")])
    await expect(commands.workspaceCommand(focus, base)).rejects.toMatchObject({
      code: "tab_gone",
    });
  await expect(
    commands.workspaceCommand({ kind: "switchSpace", spaceId: "a" }),
  ).rejects.toEqual(lost);
});
