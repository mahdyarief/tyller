// @vitest-environment jsdom
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { completion } from "./Completion";

const api = vi.hoisted(() => ({
  fsSearch: vi.fn(),

  remote: false,
}));
vi.mock("@/core/commands", () => ({ commands: api }));
vi.mock("@/core/remoteWorkspace", () => ({
  isRemoteWorkspace: () => api.remote,
  getRemoteContext: () => null,
}));

afterEach(() => {
  cleanup();
  vi.resetAllMocks();
  api.remote = false;
});

function mount(phone = false) {
  const [draft, edit] = createSignal("");
  const submit = vi.fn();
  const context = {
    model: vi.fn(),
    search: vi.fn(),
    settings: vi.fn(),
    tasks: vi.fn(),
    recall: vi.fn(),
    manage: true,
    place: { root: "/work", env: { kind: "local" as const }, canWrite: false },
  };
  let field!: HTMLTextAreaElement;
  render(() => {
    const picker = completion(() => field, {
      get draft() {
        return draft();
      },
      edit,
      context,
      submit,
      phone: () => phone,
      connected: true,
      readonly: false,
    });
    return (
      <>
        <textarea ref={field} value={draft()} {...picker.attributes} />
        <picker.Popup />
      </>
    );
  });
  const type = (value: string) => {
    fireEvent.input(field, { target: { value } });
    flush();
  };
  const key = (key: string, options = {}) => {
    fireEvent.keyDown(field, { key, ...options });
    flush();
  };
  return { field, type, key, submit, context };
}

it("chooses local actions with arrows, Enter or Tab and never sends them", async () => {
  const { field, type, key, submit, context } = mount();
  type("/");
  expect(await screen.findAllByRole("option")).toHaveLength(4);
  expect(screen.getByRole("combobox")).toBe(field);
  key("ArrowDown");
  expect(
    document.getElementById(field.getAttribute("aria-activedescendant") ?? "")
      ?.textContent,
  ).toContain("/search");
  key("Enter", { isComposing: true });
  key("Enter", { ctrlKey: true });
  expect(context.search).not.toHaveBeenCalled();
  key("Enter");
  expect(context.search).toHaveBeenCalledOnce();
  expect(field.value).toBe("");
  type("/ta");
  key("Tab");
  expect(context.tasks).toHaveBeenCalledOnce();
  type("/s");
  key("Escape");
  expect(screen.queryByRole("listbox")).toBeNull();
  expect(field.value).toBe("/s");
  expect(context.recall).not.toHaveBeenCalled();
  expect(submit).not.toHaveBeenCalled();
  type("/unknown");
  key("Enter");
  expect(submit).toHaveBeenCalledOnce();
});

it("keeps phone rows touch sized and inserts folder or file without sending", async () => {
  const { field, type, key, submit } = mount(true);
  api.fsSearch.mockResolvedValue({
    hits: [
      { path: "/work/src", name: "src", rel: "src", is_dir: true },
      { path: "/work/a file", name: "a file", rel: "a file", is_dir: false },
    ],
  });
  type("@");
  const options = await screen.findAllByRole("option");
  expect(options[0].className).toContain("max-sm:min-h-11");
  fireEvent.click(options[1]);
  flush();
  expect(field.value).toBe("'/work/a file' ");
  api.fsSearch.mockResolvedValue({
    hits: [{ path: "/work/src", name: "src", rel: "src", is_dir: true }],
  });
  type("read @sr");
  key("Enter");
  await waitFor(() =>
    expect(screen.getByRole("option").textContent).toBe("src"),
  );
  key("Tab");
  expect(field.value).toBe("read /work/src ");
  key("Enter");
  expect(submit).not.toHaveBeenCalled();
});

it("does not query files without an app grant", async () => {
  api.remote = true;
  const { type } = mount();
  type("@read");
  await new Promise((resolve) => setTimeout(resolve, 160));
  expect(api.fsSearch).not.toHaveBeenCalled();
  expect(screen.queryByRole("listbox")).toBeNull();
});
