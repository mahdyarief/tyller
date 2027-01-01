import type { ChatReply_Serialize } from "@/core/bindings";
import { setRemoteContext } from "@/core/remoteWorkspace";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import TaskActivity from "../TaskActivity";
import type { WorkerSession } from "../WorkerPanel";
import { chatRequest } from "./chatRequest";
import TaskComposer from "./TaskComposer";

vi.mock("./attachments/transfer", () => ({
  upload: vi.fn(async () => "image-handle"),
}));
vi.mock("./attachments/encode", () => ({
  encode: vi.fn(async (blob: Blob) => blob),
}));
vi.mock("./chatRequest", () => ({ chatRequest: vi.fn() }));
const api = vi.mocked(chatRequest);
const scope = { spaceId: "work", activationEpoch: 7 };
const chat = (more = {}, change = {}) =>
  ({
    kind: "snapshot",
    access: { choiceRevision: 4, ready: true, rights: {} },
    snapshot: {
      available: true,
      canAssign: true,
      readOnly: false,
      imageSupport: "supported",
      change: { generation: 3, ...change },
      ...more,
    },
  }) as unknown as ChatReply_Serialize;

beforeEach(() => {
  localStorage.clear();
  api.mockReset();
  api.mockResolvedValue(chat());
});
afterEach(cleanup);

const field = () =>
  screen.getByRole<HTMLTextAreaElement>("textbox", { name: "Comment on Ship" });
const button = () =>
  screen.getByRole<HTMLButtonElement>("button", { name: "Send" });
function show(
  send: Parameters<typeof TaskComposer>[0]["send"],
  about = "comment/2",
) {
  return render(() => (
    <TaskComposer
      scope={scope}
      about={about}
      label="Comment on Ship"
      placeholder="Comment…"
      limit={20}
      send={send}
      refused={(e) =>
        String(e).includes("task_closed") ? "This task is closed." : undefined
      }
    />
  ));
}
async function write(text: string) {
  fireEvent.input(field(), { target: { value: text } });
  flush();
  await waitFor(() => expect(button().disabled).toBe(false));
}

it("keeps a refused text and sends the same words as the same message", async () => {
  const send = vi
    .fn()
    .mockRejectedValueOnce("task_closed")
    .mockRejectedValueOnce("lost")
    .mockResolvedValue(undefined);
  show(send);
  await write("Use CSV");
  fireEvent.click(button());
  expect((await screen.findByRole("alert")).textContent).toBe(
    "This task is closed.",
  );
  expect(field().value).toBe("Use CSV");
  await waitFor(() => expect(button().disabled).toBe(false));
  fireEvent.click(button());
  await screen.findByText("Delivery uncertain. Your text is kept. Try again.");
  await waitFor(() => expect(button().disabled).toBe(false));
  fireEvent.click(button());
  await waitFor(() => expect(field().value).toBe(""));
  const [first, second, third] = send.mock.calls.map(([message]) => message);
  expect(first).toMatchObject({
    text: "Use CSV",
    generation: 3,
    choiceRevision: 4,
  });
  expect([second.request, third.request]).toEqual([
    first.request,
    first.request,
  ]);
});

it("restores an unsent draft for its own task only", async () => {
  const view = show(vi.fn());
  await write("Use CSV");
  view.unmount();
  const other = show(vi.fn(), "comment/3");
  expect(field().value).toBe("");
  other.unmount();
  show(vi.fn());
  expect(field().value).toBe("Use CSV");
});

it("says when the text is too long or the Coordinator cannot take it", async () => {
  api.mockResolvedValue(chat({ available: false }));
  const send = vi.fn();
  show(send);
  await screen.findByText(/cannot take a message now/);
  fireEvent.input(field(), { target: { value: "x".repeat(21) } });
  flush();
  expect(screen.getByRole("alert").textContent).toContain("1 byte over");
  expect(button().disabled).toBe(true);
  fireEvent.keyDown(field(), { key: "Enter" });
  expect(send).not.toHaveBeenCalled();
});

it.each(["desktop", "remote"])(
  "reopens an accepted %s comment empty",
  async (client) => {
    const remote = client === "remote";
    if (remote)
      setRemoteContext({
        session: { id: "peer", label: "Web", headless: false },
        documentNonce: "tab",
        grant: { input: true, app: true, tabs: true },
      });
    try {
      const view = show(vi.fn().mockResolvedValue(undefined));
      await write("Use CSV");
      const store = remote ? sessionStorage : localStorage;
      expect(store.length).toBeGreaterThan(0);
      fireEvent.click(button());
      await waitFor(() => expect(field().value).toBe(""));
      view.unmount();
      show(vi.fn());
      expect(field().value).toBe("");
    } finally {
      setRemoteContext(null);
      sessionStorage.clear();
    }
  },
);

it("reuses the uncertain comment ID after navigation", async () => {
  const send = vi
    .fn()
    .mockRejectedValueOnce("offline")
    .mockResolvedValue(undefined);
  const view = show(send, "comment/9");
  await write("Use CSV");
  fireEvent.click(button());
  await screen.findByRole("alert");
  view.unmount();
  show(send, "comment/9");
  expect(field().value).toBe("Use CSV");
  await waitFor(() => expect(button().disabled).toBe(false));
  fireEvent.click(button());
  await waitFor(() => expect(field().value).toBe(""));
  expect(send).toHaveBeenCalledTimes(2);
  expect(send.mock.calls[1][0]).toEqual(send.mock.calls[0][0]);
});

it.each(["new draft", "Use CSV"])(
  "an older receipt leaves version %s from a second editor untouched",
  async (text) => {
    let accept!: () => void;
    const first = show(
      () =>
        new Promise<void>((done) => {
          accept = done;
        }),
    );
    await write("Use CSV");
    fireEvent.click(button());
    await waitFor(() => expect(accept).toBeTypeOf("function"));
    const second = show(vi.fn());
    const editor = second.container.querySelector("textarea");
    if (!editor) throw Error("Missing second editor");
    fireEvent.input(editor, { target: { value: "editing" } });
    flush();
    fireEvent.input(editor, { target: { value: text } });
    flush();
    accept();
    await waitFor(() =>
      expect(first.container.querySelector("textarea")?.value).toBe(""),
    );
    expect(editor.value).toBe(text);
    first.unmount();
    second.unmount();
    show(vi.fn());
    expect(field().value).toBe(text);
  },
);

it.each(["unavailable", "denied", "model", "activation", "generation"])(
  "cancels on a fresh snapshot that differs or fails (%s)",
  async (reason) => {
    const send = vi.fn();
    show(send);
    await write("Use CSV");
    if (reason === "unavailable") api.mockRejectedValueOnce(Error("offline"));
    if (reason === "denied")
      api.mockResolvedValueOnce(chat({ canAssign: false }));
    if (reason === "model")
      api.mockResolvedValueOnce({
        ...chat(),
        access: { ready: true, choiceRevision: 5, rights: {} },
      } as unknown as ChatReply_Serialize);
    if (reason === "activation")
      api.mockResolvedValueOnce(chat({}, { activationEpoch: 8 }));
    if (reason === "generation")
      api.mockResolvedValueOnce(chat({}, { generation: 4 }));
    fireEvent.click(button());
    await screen.findByRole("alert");
    expect(send).not.toHaveBeenCalled();
    expect(field().value).toBe("Use CSV");
  },
);

it("preserves only safe plain words and retry identity when storage is blocked", async () => {
  const blocked = vi
    .spyOn(Storage.prototype, "setItem")
    .mockImplementation(() => {
      throw Error("quota");
    });
  try {
    const send = vi
      .fn()
      .mockRejectedValueOnce("offline")
      .mockResolvedValue(undefined);
    const view = show(send, "comment/77");
    await write("plain");
    fireEvent.click(button());
    await screen.findByRole("alert");
    view.unmount();
    const next = show(send, "comment/77");
    expect(field().value).toBe("plain");
    await waitFor(() => expect(button().disabled).toBe(false));
    fireEvent.click(button());
    await waitFor(() => expect(field().value).toBe(""));
    expect(send.mock.calls[1][0]).toEqual(send.mock.calls[0][0]);
    await write("sk-synthetic");
    next.unmount();
    show(send, "comment/77");
    expect(field().value).toBe("");
  } finally {
    blocked.mockRestore();
  }
});

it("requires a matching receipt and retries an uncertain comment as the same request", async () => {
  const actions: unknown[] = [];
  const session = { scope, props: {} } as unknown as WorkerSession;
  const task = {
    id: 1,
    title: "Export",
    status: "waiting",
    revision: 1,
  } as const;
  api.mockImplementation(async (_, a) => {
    if (a.kind === "taskActivity")
      return {
        kind: "activity",
        activity: { task: 1, entries: [], earlier: false },
      } as ChatReply_Serialize;
    if (a.kind === "commentTask") {
      actions.push(a);
      return {
        kind: "accepted",
        request:
          actions.length === 1 ? "comment/1/other" : `comment/1/${a.request}`,
        turn: "ok",
      };
    }
    return chat();
  });
  const mount = () =>
    render(() => (
      <TaskActivity task={task} session={session} comment focus={1} />
    ));
  const view = mount();
  const field = () => screen.getByRole<HTMLTextAreaElement>("textbox");
  const send = () =>
    screen.getByRole<HTMLButtonElement>("button", { name: "Send" });
  fireEvent.input(field(), { target: { value: "Use CSV" } });
  flush();
  await waitFor(() => expect(send().disabled).toBe(false));
  fireEvent.click(send());
  await screen.findByText(/Delivery uncertain/);
  view.unmount();
  const second = mount();
  expect(field().value).toBe("Use CSV");
  await waitFor(() => expect(send().disabled).toBe(false));
  fireEvent.click(send());
  await waitFor(() => expect(field().value).toBe(""));
  expect(actions).toHaveLength(2);
  expect(actions[0]).toEqual(actions[1]);
  second.unmount();
  mount();
  expect(field().value).toBe("");
});

it("keeps a host-identified secret editable in this field only", async () => {
  const view = show(vi.fn().mockRejectedValue("memory_secret"), "comment/88");
  await write("private words");
  fireEvent.click(button());
  await screen.findByText(/Remove the secret/);
  expect(field().value).toBe("private words");
  await write("still private");
  view.unmount();
  show(vi.fn(), "comment/88");
  expect(field().value).toBe("");
});

it("does not send a comment to the next task or a revised task after reading access", async () => {
  const [item, update] = createSignal({
    id: 1,
    title: "Export",
    status: "waiting" as const,
    revision: 1,
  });
  const session = { scope, props: {} } as unknown as WorkerSession;
  api.mockImplementation(async (_, a) =>
    a.kind === "taskActivity"
      ? ({
          kind: "activity",
          activity: { task: 1, entries: [], earlier: false },
        } as ChatReply_Serialize)
      : chat(),
  );
  render(() => (
    <TaskActivity task={item()} session={session} comment focus={1} />
  ));
  const input = () => screen.getByRole<HTMLTextAreaElement>("textbox");
  fireEvent.input(input(), { target: { value: "Export CSV" } });
  flush();
  for (const patch of [{ revision: 2 }, { id: 2 }]) {
    await waitFor(() => expect(button().disabled).toBe(false));
    let done!: (value: ChatReply_Serialize) => void;
    api.mockReturnValueOnce(
      new Promise((resolve) => {
        done = resolve;
      }),
    );
    fireEvent.click(button());
    flush();
    update({ ...item(), ...patch });
    flush();
    done(chat());
    await new Promise((resolve) => setTimeout(resolve, 0));
    flush();
  }
  expect(api.mock.calls.some(([, a]) => a.kind === "commentTask")).toBe(false);
  expect(input().value).toBe("");
});

it.each(["generation", "choice"] as const)(
  "holds the original %s after an uncertain send on the same editor",
  async (change) => {
    const send = vi.fn().mockRejectedValue(Error("lost response"));
    show(send, "comment/77");
    await write("Use CSV");
    button().click();
    await screen.findByText(/Delivery uncertain/);
    api.mockResolvedValue(
      change === "generation"
        ? chat({}, { generation: 4 })
        : ({
            ...chat(),
            access: { ready: true, choiceRevision: 5, rights: {} },
          } as ChatReply_Serialize),
    );
    for (let attempt = 0; attempt < 3; attempt++) {
      button().click();
      flush();
      await waitFor(() =>
        expect(screen.queryByText("Sending comment…")).toBeNull(),
      );
    }
    expect(send).toHaveBeenCalledTimes(1);
    expect(button().disabled).toBe(true);
    expect(field().value).toBe("Use CSV");
    fireEvent.click(screen.getByText("Discard draft"));
    flush();
    expect(field().value).toBe("");
  },
);

it.each(["original", "changed"])(
  "retains the uploaded comment only for the %s destination",
  async (mode) => {
    vi.stubGlobal(
      "URL",
      class extends URL {
        static createObjectURL = vi.fn(() => "blob:preview");
        static revokeObjectURL = vi.fn();
      },
    );
    try {
      const send = vi
        .fn()
        .mockRejectedValueOnce("lost")
        .mockResolvedValue(undefined);
      const view = show(send, "comment/90");
      await write("Photo");
      fireEvent.change(screen.getByLabelText("Choose images"), {
        target: {
          files: [
            new File(["data"], "private-path.png", { type: "image/png" }),
          ],
        },
      });
      flush();
      await waitFor(() => expect(button().disabled).toBe(false));
      button().click();
      await screen.findByText(/Delivery uncertain/);
      expect(send.mock.calls[0][0].images).toEqual(["image-handle"]);
      view.unmount();
      expect(JSON.stringify(localStorage)).not.toMatch(
        /image-handle|private-path|Image #/,
      );
      if (mode === "changed")
        api.mockResolvedValue(chat({}, { generation: 5 }));
      show(send, "comment/90");
      expect(screen.getByLabelText("Remove image 1")).toBeTruthy();
      if (mode === "original") {
        await waitFor(() => expect(button().disabled).toBe(false));
        button().click();
        await waitFor(() => expect(field().value).toBe(""));
        expect(send).toHaveBeenCalledTimes(2);
        expect(send.mock.calls[1][0]).toEqual(send.mock.calls[0][0]);
      } else {
        await screen.findByText(/original context is unavailable/);
        button().click();
        button().click();
        flush();
        expect(send).toHaveBeenCalledTimes(1);
        expect(field().readOnly).toBe(true);
        fireEvent.click(screen.getByText("Discard draft"));
        flush();
        expect(field().value).toBe("");
      }
    } finally {
      vi.unstubAllGlobals();
    }
  },
);

it("does not retry an uncertain comment after permission is lost", async () => {
  const send = vi.fn().mockRejectedValue("lost");
  show(send);
  await write("Use CSV");
  button().click();
  await screen.findByText(/Delivery uncertain/);
  api.mockResolvedValue(chat({ canAssign: false }));
  button().click();
  await screen.findByText(/cannot take a message/);
  button().click();
  flush();
  expect(send).toHaveBeenCalledTimes(1);
  expect(field().value).toBe("Use CSV");
});
