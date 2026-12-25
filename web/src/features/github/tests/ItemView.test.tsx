import { type RemoteContext, setRemoteContext } from "@/core/remoteWorkspace";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@solidjs/testing-library";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ItemView } from "../ItemView";
import { files, item, pull, repo } from "./data";

const native = vi.hoisted(() => ({
  githubItem: vi.fn(),
  githubFiles: vi.fn(),
  githubMerge: vi.fn(),
  reviewFiles: vi.fn(),
}));
vi.mock("@/core/commands", () => ({ commands: native }));

beforeEach(() => {
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    },
  );
  vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(400);
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  setRemoteContext(null);
  vi.clearAllMocks();
});

it("shows the description, checks and a supplied patch in Review", async () => {
  native.githubItem.mockResolvedValue(
    item({ body: "Preserve the **entire cart**." }),
  );
  native.githubFiles.mockResolvedValue(files());
  render(() => <ItemView item={{ repo, number: 7 }} onClose={() => {}} />);
  await screen.findByText("entire cart");
  fireEvent.click(screen.getByRole("button", { name: /1 check passed/ }));
  await screen.findByText("test");
  fireEvent.click(await screen.findByRole("button", { name: /src\/cart.ts/ }));
  await screen.findByRole("region", { name: "Changes in src/cart.ts" });
  expect(native.reviewFiles).not.toHaveBeenCalled();
  expect(screen.queryByRole("button", { name: "Undo file" })).toBeNull();
});

it("only merges after confirmation and pins that request to the displayed commit", async () => {
  native.githubItem.mockResolvedValue(item());
  native.githubFiles.mockResolvedValue(files());
  native.githubMerge.mockResolvedValue(null);
  render(() => <ItemView item={{ repo, number: 7 }} onClose={() => {}} />);
  const start = await screen.findByRole("button", { name: "Merge…" });
  fireEvent.click(start);
  await screen.findByRole("dialog", { name: "Squash and merge #7 into main?" });
  expect(native.githubMerge).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(native.githubMerge).not.toHaveBeenCalled();
  fireEvent.click(start);
  fireEvent.click(
    await screen.findByRole("radio", { name: "Rebase and merge" }),
  );
  await screen.findByRole("dialog", { name: "Rebase and merge #7 into main?" });
  fireEvent.click(screen.getByRole("button", { name: "Rebase and merge" }));
  await waitFor(() =>
    expect(native.githubMerge).toHaveBeenCalledWith(repo, 7, "rebase", "h1"),
  );
});

const device = (tabs: boolean): RemoteContext => ({
  session: { id: "s", label: "remote-s" },
  grant: { input: true, tabs, app: true },
  documentNonce: "0".repeat(32),
});

it("offers the merge to a paired device only with full access", async () => {
  native.githubItem.mockResolvedValue(item({ number: 8 }));
  native.githubFiles.mockResolvedValue(files());
  setRemoteContext(device(false));
  render(() => <ItemView item={{ repo, number: 8 }} onClose={() => {}} />);
  await screen.findByRole("button", { name: /src\/cart.ts/ });
  expect(screen.queryByRole("button", { name: "Merge…" })).toBeNull();
  cleanup();
  setRemoteContext(device(true));
  render(() => <ItemView item={{ repo, number: 8 }} onClose={() => {}} />);
  await screen.findByRole("button", { name: "Merge…" });
});

it("does not offer a merge that GitHub blocks", async () => {
  native.githubItem.mockResolvedValue(
    item({ number: 9, pull: pull({ mergeable: "blocked" }) }),
  );
  native.githubFiles.mockResolvedValue(files());
  render(() => <ItemView item={{ repo, number: 9 }} onClose={() => {}} />);
  await screen.findByRole("button", { name: /src\/cart.ts/ });
  await screen.findByText("Merging is blocked");
  expect(screen.queryByRole("button", { name: "Merge…" })).toBeNull();
});

it("keeps the question open and says so when new commits arrived", async () => {
  native.githubItem.mockResolvedValue(item({ number: 10 }));
  native.githubFiles.mockResolvedValue(files());
  native.githubMerge.mockRejectedValue({ kind: "moved" });
  render(() => <ItemView item={{ repo, number: 10 }} onClose={() => {}} />);
  fireEvent.click(await screen.findByRole("button", { name: "Merge…" }));
  fireEvent.click(
    await screen.findByRole("button", { name: "Squash and merge" }),
  );
  await screen.findByText("New commits arrived. Look at them first.");
  expect(screen.queryByRole("dialog")).not.toBeNull();
});
