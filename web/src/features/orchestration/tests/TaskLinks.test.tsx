// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { afterEach, beforeAll, beforeEach, expect, it, vi } from "vitest";
import { TaskLinks } from "../TaskLinks";
import { readLink } from "../taskLinkModel";

const { commands, openUrl } = vi.hoisted(() => ({
  commands: { githubRepository: vi.fn(), githubMine: vi.fn(), githubItem: vi.fn() },
  openUrl: vi.fn(async (_url: string) => {}),
}));
vi.mock("@/core/commands", () => ({ commands }));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl }));

let repo = { host: "github.com", owner: "o", name: "r" };
let folder = "";
let count = 0;
// Loading the lazy part for the first time takes longer than a test waits.
beforeAll(async () => {
  await import("../LiveLinks");
});
beforeEach(() => {
  // Answers are kept per folder and repository, so each test has its own.
  count += 1;
  folder = `/work/${count}`;
  repo = { ...repo, name: `r${count}` };
  for (const command of Object.values(commands)) command.mockReset();
  openUrl.mockClear();
  commands.githubRepository.mockImplementation(async () => repo);
  commands.githubMine.mockResolvedValue([]);
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});
const page = () => `https://github.com/o/${repo.name}`;
const row = (number: number, branch: string, more = {}) => ({
  number, title: `Title ${number}`, state: "open", branch, checks: "running", ...more,
});

it("reads each kind of link", () => {
  expect(readLink("983618b0c1d2")).toMatchObject({ kind: "commit", label: "983618b", url: undefined });
  expect(readLink("#12", repo)).toMatchObject({ label: "#12", number: 12, url: `${page()}/pull/12` });
  expect(readLink("https://git.example.org/a/b/commit/983618b", repo).url).toBe(
    "https://git.example.org/a/b/commit/983618b",
  );
});

it("opens a commit and asks nothing without a folder", async () => {
  render(() => <TaskLinks task={{ links: [`${page()}/commit/983618b0`, "1234567"], branch: "work" }} />);
  fireEvent.click(screen.getByRole("button", { name: "Commit 983618b" }));
  expect(openUrl).toHaveBeenCalledWith(`${page()}/commit/983618b0`);
  expect(screen.getByTitle("Commit 1234567").tagName).toBe("SPAN");
  expect(commands.githubRepository).not.toHaveBeenCalled();
});

it("shows plain chips when GitHub cannot be read", async () => {
  commands.githubRepository.mockRejectedValue({ kind: "noGh" });
  render(() => <TaskLinks folder={folder} task={{ links: [`${page()}/pull/3`, "#4"], branch: "work" }} />);
  await vi.waitFor(() => expect(commands.githubRepository).toHaveBeenCalled());
  expect(screen.getByRole("button", { name: "Pull request #3" })).toBeTruthy();
  expect(screen.getByTitle("Pull request #4")).toBeTruthy();
  expect(commands.githubMine).not.toHaveBeenCalled();
  expect(commands.githubItem).not.toHaveBeenCalled();
});

it("finds the pull request of the branch with its state and checks", async () => {
  commands.githubMine.mockResolvedValue([row(7, "work"), row(8, "other")]);
  render(() => <TaskLinks folder={folder} task={{ branch: "work" }} />);
  const chip = await screen.findByRole("button", {
    name: "Pull request #7, Title 7, Open, checks: running",
  });
  fireEvent.click(chip);
  expect(openUrl).toHaveBeenCalledWith(`${page()}/pull/7`);
  expect(screen.queryByText("#8")).toBeNull();
  expect(commands.githubItem).not.toHaveBeenCalled();
});

it("does not guess between two pull requests of one branch", async () => {
  commands.githubMine.mockResolvedValue([row(7, "work"), row(8, "work")]);
  render(() => <TaskLinks folder={folder} task={{ links: ["983618b"], branch: "work" }} />);
  await screen.findByRole("button", { name: "Commit 983618b" });
  await vi.waitFor(() => expect(commands.githubMine).toHaveBeenCalled());
  expect(screen.queryByText("#7")).toBeNull();
});

it("asks for a merged one by number, but never about another repository", async () => {
  commands.githubItem.mockResolvedValue({
    number: 5, title: "Merged one", state: "merged", pull: { checks: { state: "passed" } },
  });
  render(() => (
    <TaskLinks folder={folder} task={{ links: ["#5", "https://github.com/else/where/pull/6"] }} />
  ));
  await screen.findByRole("button", {
    name: "Pull request #5, Merged one, Merged, checks: passed",
  });
  expect(commands.githubItem.mock.calls).toEqual([[repo, 5]]);
  expect(screen.getByRole("button", { name: "Pull request #6" })).toBeTruthy();
});

it("asks nothing more once it is closed", async () => {
  vi.useFakeTimers({ toFake: ["setInterval", "clearInterval", "Date"] });
  commands.githubMine.mockResolvedValue([row(7, "work")]);
  const view = render(() => <TaskLinks folder={folder} task={{ branch: "work" }} />);
  await screen.findByText("#7");
  view.unmount();
  vi.advanceTimersByTime(10 * 60_000);
  window.dispatchEvent(new Event("focus"));
  await Promise.resolve();
  expect(commands.githubMine).toHaveBeenCalledTimes(1);
});

it("keeps a closed row to three links, pull requests first", () => {
  const links = ["#4", "1111111", "2222222", "3333333", "4444444"];
  const view = render(() => <TaskLinks short task={{ links }} />);
  expect(view.container.textContent).toBe("#433333334444444+2");
  view.unmount();
  const open = render(() => <TaskLinks task={{ links }} />);
  expect(open.container.textContent).toBe(`#4${links.slice(1).join("")}`);
});
