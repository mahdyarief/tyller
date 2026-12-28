// @vitest-environment jsdom
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@solidjs/testing-library";
import { flush } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { CoordinatorChat } from "../../CoordinatorChat";
import { reply, record } from "../fixtures";
import { rows } from "../history";
import { messageDraft } from "./draft";
import { SentImages } from "./Photo";
import type { ChatRequest } from "@/core/bindings";

const api = vi.hoisted(() => ({
  chat: vi.fn(),
  upload: vi.fn(),
  read: vi.fn(),
  native: vi.fn(),
  encode: vi.fn(),
  remote: false,
}));
vi.mock("@/core/bindings", () => ({ commands: { coordinatorChat: api.chat } }));
vi.mock("@/core/state", () => ({
  useStateStreamToken: () => () => "open",
  useTopic: () => ({}),
}));
vi.mock("@/core/remoteWorkspace", async (original) => ({
  ...(await original<typeof import("@/core/remoteWorkspace")>()),
  isRemoteWorkspace: () => api.remote,
}));
vi.mock("@tauri-apps/api/core", async (original) => ({
  ...(await original<typeof import("@tauri-apps/api/core")>()),
  isTauri: () => true,
}));
vi.mock("@/core/pathDrop", () => ({
  listenNativePaths: () => undefined,
  registerPathTarget: () => () => {},
}));
vi.mock("./encode", () => ({ encode: api.encode }));
vi.mock("./transfer", () => ({
  upload: api.upload,
  readImage: api.read,
  nativeImage: api.native,
}));
let serial = 0;
let space = "";
let state: ReturnType<typeof reply> = reply({ imageSupport: "supported" });
const file = () =>
  new File(["fixture"], "private-path.png", { type: "image/png" });
const mount = () =>
  render(() => <CoordinatorChat spaceId={space} activationEpoch={4} />);
const picker = () => screen.getByLabelText("Choose images");
const send = () =>
  screen.getByRole<HTMLButtonElement>("button", { name: "Send" });
const attach = (files = [file()]) => {
  fireEvent.change(picker(), { target: { files } });
  flush();
};
const input = () => screen.findByRole<HTMLTextAreaElement>("textbox");
const staged = () =>
  waitFor(() => expect(screen.queryByText("Uploading")).toBeNull());
beforeEach(() => {
  space = `space${++serial}`;
  state = reply({ imageSupport: "supported" });
  Object.assign(state.access, { choiceRevision: 1 });
  api.remote = false;
  api.chat.mockImplementation(async ({ action }: ChatRequest) =>
    action.kind === "sendMessage"
      ? { kind: "accepted", request: action.request, turn: "sent" }
      : state,
  );
  api.encode.mockImplementation(async (blob) => blob);
  api.upload.mockResolvedValue("valid");
  api.native.mockResolvedValue(file());
  vi.stubGlobal(
    "URL",
    class extends URL {
      static createObjectURL = vi.fn(() => "blob:preview");
      static revokeObjectURL = vi.fn();
    },
  );
});
afterEach(() => {
  cleanup();
  localStorage.clear();
  sessionStorage.clear();
  vi.unstubAllGlobals();
  vi.resetAllMocks();
});

it("pastes image files once, inserts accompanying text at the selection and leaves plain text alone", async () => {
  mount();
  const field = await input();
  fireEvent.input(field, { target: { value: "abc" } });
  flush();
  field.setSelectionRange(1, 2);
  const image = file();
  expect(
    fireEvent.paste(field, {
      clipboardData: {
        getData: () => "new",
        files: [image],
        items: [{ type: image.type, getAsFile: () => image }],
      },
    }),
  ).toBe(false);
  await waitFor(() => expect(api.upload).toHaveBeenCalledOnce());
  await staged();
  expect(field.value).toBe("anewc");
  expect(api.upload).toHaveBeenCalledOnce();
  expect(api.native).not.toHaveBeenCalled();
  expect(
    fireEvent.paste(field, {
      clipboardData: { getData: () => "text", files: [], items: [] },
    }),
  ).toBe(true);
  expect(JSON.stringify(localStorage)).not.toContain("private-path");
  expect(JSON.stringify(localStorage)).not.toContain("blob:");
});

it("uses the native fallback only when desktop clipboard bytes are missing", async () => {
  mount();
  const field = await input();
  fireEvent.paste(field, {
    clipboardData: { getData: () => "", files: [], items: [], types: [] },
  });
  await waitFor(() => expect(api.native).toHaveBeenCalledOnce());
  await staged();
  expect(send().disabled).toBe(false);
});

it("reserves slots, blocks sending during upload, retries failures and sends only images in order", async () => {
  let release!: (id: string) => void;
  api.upload
    .mockImplementationOnce(
      () =>
        new Promise((r) => {
          release = r;
        }),
    )
    .mockRejectedValueOnce(Error())
    .mockResolvedValueOnce("second");
  mount();
  await input();
  attach([file(), file()]);
  await waitFor(() => expect(api.upload).toHaveBeenCalledOnce());
  expect(send().disabled).toBe(true);
  release("first");
  const retry = await screen.findByLabelText("Retry image 2");
  expect(send().disabled).toBe(true);
  fireEvent.click(retry);
  await waitFor(() => expect(send().disabled).toBe(false));
  fireEvent.click(send());
  await waitFor(() =>
    expect(screen.queryByLabelText("Remove image 1")).toBeNull(),
  );
  expect(api.chat.mock.calls[1][0].action).toMatchObject({
    images: ["first", "second"],
    choiceRevision: 1,
    text: "",
  });
  expect(URL.revokeObjectURL).toHaveBeenCalled();
});

it("keeps a rejected draft in memory over a remount and blocks only unsupported choices", async () => {
  const view = mount();
  const field = await input();
  fireEvent.input(field, { target: { value: "caption" } });
  attach();
  await staged();
  api.chat.mockRejectedValueOnce({
    code: "forbidden",
    message: "images_unsupported",
  });
  fireEvent.click(send());
  await screen.findByText(/This model can't read/);
  view.unmount();
  state.snapshot.imageSupport = "unsupported";
  const blocked = mount();
  expect((await input()).value).toBe("caption");
  expect(send().disabled).toBe(true);
  expect(screen.getByLabelText("Remove image 1")).toBeTruthy();
  blocked.unmount();
  state.snapshot.imageSupport = "unknown";
  mount();
  await screen.findByText("This model may not read images.");
  expect(send().disabled).toBe(false);
  fireEvent.click(screen.getByLabelText("Remove image 1"));
  flush();
  expect(screen.queryByText("This model may not read images.")).toBeNull();
});

it("accepts visitor files on the composer and refuses other types without losing the image", async () => {
  api.remote = true;
  mount();
  const field = await input();
  fireEvent.drop(field, {
    dataTransfer: {
      types: ["Files"],
      files: [file(), new File(["data"], "no.txt")],
    },
  });
  await screen.findByText("Only images can be dropped from this computer.");
  await staged();
  expect(api.upload).toHaveBeenCalledOnce();
  expect(api.native).not.toHaveBeenCalled();
  expect(send().disabled).toBe(false);
});

it("bounds image count and total bytes and keeps previously valid files", async () => {
  const d = messageDraft({ spaceId: space, activationEpoch: 4 }, false);
  const dispose = d.mount();
  api.encode.mockResolvedValue(new Blob([new Uint8Array(2 * 1024 * 1024)]));
  d.add(Array.from({ length: 5 }, file), 2);
  flush();
  expect(d.items()).toHaveLength(4);
  expect(d.error()).toMatch(/4 images/);
  await waitFor(() => expect(d.error()).toMatch(/6 MiB/));
  expect(d.items()).toHaveLength(3);
  expect(api.upload).toHaveBeenCalledTimes(3);
  d.clear();
  dispose();
});

it("does not restore a removed upload or cross Spaces", async () => {
  let release!: (id: string) => void;
  api.upload.mockImplementationOnce(
    () =>
      new Promise((r) => {
        release = r;
      }),
  );
  const first = mount();
  await input();
  attach();
  await waitFor(() => expect(api.upload).toHaveBeenCalledOnce());
  fireEvent.click(screen.getByLabelText("Remove image 1"));
  flush();
  first.unmount();
  space += "other";
  mount();
  await input();
  release("old");
  flush();
  expect(send().disabled).toBe(true);
  expect(screen.queryByLabelText("Remove image 1")).toBeNull();
});

it("loads sent images even for a read-only Space and handles a missing reference", async () => {
  const records = [
    {
      ...record(1, ""),
      item: {
        kind: "user" as const,
        text: "",
        images: ["a", "b"],
        fingerprint: "f",
      },
    },
  ];
  state = reply({
    canAssign: false,
    readOnly: true,
    page: { records, nextBefore: null },
  });
  api.read.mockResolvedValueOnce(file()).mockRejectedValueOnce(Error());
  mount();
  await screen.findByText("Image unavailable");
  expect(screen.queryByRole("textbox")).toBeNull();
  expect(screen.getByLabelText("Open image 1")).toBeTruthy();
  expect(api.read).toHaveBeenCalledWith(
    { spaceId: space, activationEpoch: 4 },
    "t",
    "a",
  );
  expect(
    rows([
      ...records,
      {
        ...record(2, ""),
        item: { kind: "user", text: "end", fingerprint: "f" },
      },
    ])[0],
  ).toMatchObject({ images: ["a", "b"], user: "end" });
});

it("allows Stop while pending and retries an uncertain image queue request with the same references", async () => {
  state.snapshot.activeTurn = "other";
  const first = mount();
  await input();
  attach();
  await staged();
  expect(
    screen.getByRole<HTMLButtonElement>("button", { name: "Stop reply" })
      .disabled,
  ).toBe(false);
  api.chat.mockRejectedValueOnce(Error("offline"));
  fireEvent.click(screen.getByText("Queue message"));
  await screen.findByText(/Delivery uncertain/);
  const original = api.chat.mock.calls[1][0];
  first.unmount();
  mount();
  await screen.findByText("Retry message");
  fireEvent.click(screen.getByText("Retry message"));
  await waitFor(() =>
    expect(screen.queryByText(/Delivery uncertain/)).toBeNull(),
  );
  const sends = api.chat.mock.calls.filter(
    ([r]) => r.action.kind === "sendMessage",
  );
  expect(sends.map(([r]) => r)).toEqual([original, original]);
  expect(api.upload).toHaveBeenCalledOnce();
});

it("unreadable selections do not clear valid images or submit", async () => {
  mount();
  await input();
  attach([]);
  expect(api.encode).not.toHaveBeenCalled();
  api.encode.mockRejectedValueOnce(Error("corrupt"));
  attach([file(), file()]);
  await screen.findByText("Could not read this image.");
  await staged();
  expect(api.upload).toHaveBeenCalledOnce();
  expect(send().disabled).toBe(false);
});

it("inserts desktop files on the image button only", async () => {
  mount();
  const field = await input();
  const drop = { dataTransfer: { types: ["Files"], files: [file()] } };
  fireEvent.drop(field, drop);
  expect(api.encode).not.toHaveBeenCalled();
  fireEvent.drop(screen.getByLabelText("Add image"), drop);
  await waitFor(() => expect(api.upload).toHaveBeenCalledOnce());
  expect(field.value).toBe("");
});

it("defers a sent image until visible and releases its URL on unmount", async () => {
  let visible!: (hits: { isIntersecting: boolean }[]) => void;
  const disconnect = vi.fn();
  vi.stubGlobal(
    "IntersectionObserver",
    class {
      constructor(callback: typeof visible) {
        visible = callback;
      }
      observe = vi.fn();
      disconnect = disconnect;
    },
  );
  api.read.mockResolvedValueOnce(file());
  const view = render(() => (
    <SentImages
      scope={{ spaceId: space, activationEpoch: 4 }}
      turn="sent"
      ids={["image"]}
    />
  ));
  visible([{ isIntersecting: false }]);
  expect(api.read).not.toHaveBeenCalled();
  visible([{ isIntersecting: true }]);
  await screen.findByLabelText("Open image 1");
  expect(api.read).toHaveBeenCalledOnce();
  expect(disconnect).toHaveBeenCalled();
  view.unmount();
  expect(URL.revokeObjectURL).toHaveBeenCalledWith("blob:preview");
});
