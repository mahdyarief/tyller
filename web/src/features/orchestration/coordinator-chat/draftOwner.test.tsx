// @vitest-environment jsdom
import type { ChatReply_Serialize } from "@/core/bindings";
import { resolveRemoteContext } from "@/core/remoteResolve";
import { setRemoteContext } from "@/core/remoteWorkspace";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@solidjs/testing-library";
import { flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { chatRequest } from "./chatRequest";
import { composerDraft } from "./draft";
import { drafts } from "./draftStorage";
import TaskComposer from "./TaskComposer";

vi.mock("./chatRequest", () => ({ chatRequest: vi.fn() }));

const scope = { spaceId: "test", activationEpoch: 7 };
function pair(device: string, epoch: string, doc: string) {
  const session = resolveRemoteContext({
    id: doc.repeat(32),
    deviceName: "Phone",
    label: `remote-${device.repeat(16)}-12345678`,
    tab: "12345678",
    documentNonce: doc.repeat(32),
    grantEpoch: epoch,
    grant: { app: true, input: true, tabs: true },
  });
  expect(session).toBeTruthy();
  setRemoteContext(session);
}
afterEach(() => {
  cleanup();
  setRemoteContext(null);
  sessionStorage.clear();
});
it.each([undefined, "comment/1@100", "answer/1/2@100"])(
  "keeps %s words and request with one browser device and grant",
  (about) => {
    const open = () => composerDraft("test", 7, true, undefined, about);
    pair("a", "1", "c");
    const original = open();
    original.edit("Use CSV");
    const request = original.request();
    if (!about?.startsWith("answer"))
      original.submitted({ text: "Use CSV", request, generation: 2 });
    for (const [device, epoch] of [
      ["b", "1"],
      ["a", "2"],
    ]) {
      pair(device, epoch, "d");
      const other = open();
      expect(other.draft()).toBe("");
      expect(other.request()).not.toBe(request);
      expect(drafts(true).earlier(scope, 1, 100)).toEqual([]);
      other.edit("Only here");
    }
    pair("a", "1", "e");
    const restored = open();
    expect(restored.draft()).toBe("Use CSV");
    if (about?.startsWith("answer"))
      expect(drafts(true).earlier(scope, 1, 100)).toEqual([2]);
    else expect(restored.request()).toBe(request);
    for (const doc of ["c", "d", "e"])
      expect(JSON.stringify(sessionStorage)).not.toContain(doc.repeat(32));
  },
);
it("does not claim unscoped old tab data for a newly paired device", () => {
  const legacy = 'tyller.coordinator.draft:["test",7]';
  sessionStorage.setItem(legacy, "Old tab");
  pair("a", "1", "c");
  expect(composerDraft("test", 7, true).draft()).toBe("");
  expect(sessionStorage.getItem(legacy)).toBe("Old tab");
});
it("isolates the in-memory fallback when storage is denied", () => {
  const blocked = vi
    .spyOn(Storage.prototype, "setItem")
    .mockImplementation(() => {
      throw Error("quota");
    });
  try {
    const open = () =>
      composerDraft("blocked", 7, true, undefined, "comment/2@100");
    pair("a", "1", "c");
    const a = open();
    a.edit("Here");
    a.submitted({ text: "Here", request: a.request(), generation: 1 });
    expect(open().request()).toBe(a.request());
    pair("a", "2", "c");
    expect(open().draft()).toBe("");
    expect(open().request()).not.toBe(a.request());
    a.edit("Too late");
    expect(open().draft()).toBe("");
  } finally {
    blocked.mockRestore();
  }
});

it.each([
  ["a", "2"],
  ["b", "1"],
])(
  "invalidates the pending access check for %s grant %s",
  async (device, epoch) => {
    const chat = {
      kind: "snapshot",
      snapshot: {
        change: { generation: 2 },
        available: true,
        readOnly: false,
        canAssign: true,
      },
      access: { choiceRevision: 1, ready: true, rights: {} },
    } as unknown as ChatReply_Serialize;
    const api = vi.mocked(chatRequest);
    api.mockResolvedValue(chat);
    const send = vi.fn().mockResolvedValue(undefined);
    pair("a", "1", "c");
    render(() => (
      <TaskComposer
        scope={scope}
        about="comment/2"
        label="New comment"
        placeholder="Comment"
        limit={100}
        send={send}
      />
    ));
    const input = () => screen.getByRole<HTMLTextAreaElement>("textbox");
    const button = () =>
      screen.getByRole<HTMLButtonElement>("button", { name: "Send" });
    fireEvent.input(input(), { target: { value: "Original only" } });
    flush();
    await waitFor(() => expect(button().disabled).toBe(false));
    let resolve!: (reply: ChatReply_Serialize) => void;
    api.mockReturnValueOnce(
      new Promise((done) => {
        resolve = done;
      }),
    );
    button().click();
    flush();
    await screen.findByText("Sending comment…");
    pair(device, epoch, "c");
    resolve(chat);
    await new Promise((done) => setTimeout(done, 0));
    flush();
    expect(input().value).toBe("");
    expect(send).not.toHaveBeenCalled();
    pair("a", "1", "d");
    flush();
    await waitFor(() => expect(button().disabled).toBe(false));
    expect(input().value).toBe("Original only");
    expect(send).not.toHaveBeenCalled();
    button().click();
    await waitFor(() => expect(input().value).toBe(""));
    expect(send).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({
        text: "Original only",
        generation: 2,
        choiceRevision: 1,
      }),
    );
  },
);

it("keeps written and selected row answers with just one paired device and grant", () => {
  pair("a", "1", "c");
  const about = "answer/1/2/format@100";
  const slot = () => drafts(true).slot(scope, about);
  const saved = slot();
  const value = JSON.stringify({
    selected: ["CSV"],
    text: "Name",
    other: true,
  });
  saved.save(value);
  for (const [device, grant] of [
    ["b", "1"],
    ["a", "2"],
  ]) {
    pair(device, grant, "d");
    expect(slot().initial).toBe("");
    saved.save("Lost access");
  }
  pair("a", "1", "e");
  expect(slot().initial).toBe(value);
  expect(drafts(true).slot(scope, "answer/1/3/format@100").initial).toBe("");
  expect(drafts(true).slot(scope, "answer/1/2/name@100").initial).toBe("");
});
