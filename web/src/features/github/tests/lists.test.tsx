import type { PullSelection } from "@/features/review/pullSelection";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@solidjs/testing-library";
import { flush } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { PullSection } from "../PullSection";

const native = vi.hoisted(() => ({
  githubRepository: vi.fn(),
  githubMine: vi.fn(),
  githubSearch: vi.fn(),
}));
const copy = vi.hoisted(() => vi.fn(async () => {}));
vi.mock("@/core/commands", () => ({ commands: native }));
vi.mock("@/core/textClipboard", () => ({ writeClipboardText: copy }));
vi.mock("@/ui/toast", () => ({ toast: vi.fn() }));

let folder = "";
let repo = { host: "github.com", owner: "ada", name: "" };
let count = 0;
let selection: PullSelection | undefined;
const opened = (event: WindowEventMap["tyller:open-github-item"]) => {
  selection = event.detail;
};
const rows = (many: number) =>
  Array.from({ length: many }, (_, at) => ({
    number: 50 - at,
    title: `Change ${50 - at}`,
    state: "open",
    branch: `fix/${50 - at}`,
    checks: at ? "passed" : "failed",
  }));

beforeEach(() => {
  vi.clearAllMocks();
  selection = undefined;
  window.addEventListener("tyller:open-github-item", opened);
  folder = `/work/${++count}`;
  repo = { ...repo, name: `r${count}` };
  native.githubRepository.mockResolvedValue(repo);
  native.githubMine.mockResolvedValue(rows(6));
});
afterEach(() => {
  cleanup();
  window.removeEventListener("tyller:open-github-item", opened);
  flush();
});

it("lists the newest few and opens one in the panel", async () => {
  render(() => <PullSection repo={folder} env={null} />);
  await screen.findByText("Change 50");
  expect(screen.queryByText("Change 46")).toBeNull();
  fireEvent.click(screen.getByText("Show 2 more"));
  flush();
  fireEvent.click(screen.getByText("Change 45"));
  flush();
  expect(selection).toEqual({ folder, repo, number: 45 });
});

it("is not there without GitHub", async () => {
  native.githubRepository.mockRejectedValue({ kind: "notGithub" });
  const ui = render(() => <PullSection repo={folder} env={null} />);
  await waitFor(() => expect(native.githubRepository).toHaveBeenCalled());
  await Promise.resolve();
  flush();
  expect(ui.container.textContent).toBe("");
});

it("finds any pull request or issue and opens the first with Enter", async () => {
  native.githubMine.mockResolvedValue([]);
  native.githubSearch.mockResolvedValue([
    { number: 7, title: "Line spacing", state: "open", branch: null },
  ]);
  render(() => <PullSection repo={folder} env={null} />);
  const name = "Search pull requests and issues";
  fireEvent.click(await screen.findByRole("button", { name }));
  flush();
  const field = screen.getByRole("textbox", { name });
  fireEvent.input(field, { target: { value: "spacing" } });
  flush();
  await screen.findByText("Line spacing");
  expect(native.githubSearch).toHaveBeenCalledWith(repo, "spacing");
  fireEvent.keyDown(field, { key: "Enter" });
  flush();
  expect(selection?.number).toBe(7);
  fireEvent.keyDown(field, { key: "Escape" });
  flush();
  expect(screen.queryByText("Line spacing")).toBeNull();
  expect(screen.queryByRole("textbox", { name })).toBeNull();
});

it.each([
  { kind: "wsl", distro: "Ubuntu" },
  { kind: "ssh", host: "qa" },
] as const)(
  "hides the section in %j without contacting the host",
  async (env) => {
    render(() => <PullSection repo={folder} env={env} />);
    flush();
    await new Promise((done) => setTimeout(done, 20));
    expect(native.githubRepository).not.toHaveBeenCalled();
    expect(screen.queryByLabelText("Pull requests")).toBeNull();
  },
);

it("hides the section when gh is missing", async () => {
  native.githubRepository.mockRejectedValue({ kind: "noGh" });
  const ui = render(() => <PullSection repo={folder} env={null} />);
  await waitFor(() => expect(native.githubRepository).toHaveBeenCalled());
  await Promise.resolve();
  flush();
  expect(ui.container.textContent).toBe("");
});

it("gives the command to sign in", async () => {
  native.githubRepository.mockRejectedValue({
    kind: "signedOut",
    host: "git.acme.dev",
  });
  render(() => <PullSection repo={folder} env={null} />);
  fireEvent.click(await screen.findByText("Sign in"));
  expect(copy).toHaveBeenCalledWith("gh auth login --hostname git.acme.dev");
});
