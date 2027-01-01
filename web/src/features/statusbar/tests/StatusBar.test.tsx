import { StatusBar } from "@/features/statusbar/StatusBar";
import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";

const native = vi.hoisted(() => ({
  listSubdirs: vi.fn(),
  wslListDistros: vi.fn(),
  sysResourceUsage: vi.fn(async () => ({
    cpuPercent: 5,
    memUsedBytes: 1,
    memTotalBytes: 2,
    tyllerBytes: 1,
    load1: 0,
    cpuCount: 1,
    hostName: "host",
    disks: [],
  })),
}));
vi.mock("@/core/commands", () => ({ commands: native }));
vi.mock("@/core/platform", () => ({ IS_WINDOWS: true }));

afterEach(cleanup);

it("loads native subfolders for the active workspace and keeps the path topic authoritative", async () => {
  native.listSubdirs.mockResolvedValue(["src"]);
  const [cwd, setCwd] = createSignal("/home/dev/project");
  const [privateActive, setPrivateActive] = createSignal(true);
  const onCd = vi.fn();
  const view = render(() => (
    <StatusBar
      cwd={cwd()}
      home="/home/dev"
      onCd={onCd}
      privateActive={privateActive()}
      showHidden
      environment={{ kind: "wsl", distro: "Debian" }}
      diagnostics={{ errors: 1, warnings: 2 }}
    />
  ));
  expect(await view.findByText("Private terminal")).toBeDefined();
  expect(view.getByText("1")).toBeDefined();
  expect(view.getByText("2")).toBeDefined();
  expect(native.listSubdirs).not.toHaveBeenCalled();
  view.getByRole("button", { name: "Home" }).click();
  expect(onCd).toHaveBeenCalledWith("/home/dev");
  const project = view.getByRole("button", { name: "project" });
  project.click();
  flush();
  const src = await screen.findByRole("menuitem", { name: "src" });
  expect(native.listSubdirs).toHaveBeenCalledWith("/home/dev/project", true, {
    kind: "wsl",
    distro: "Debian",
  });
  fireEvent.keyDown(screen.getByRole("menu"), { key: "ArrowDown" });
  expect(document.activeElement).toBe(src);
  fireEvent.keyDown(src, { key: "Escape" });
  flush();
  expect(screen.queryByRole("menu")).toBeNull();
  expect(document.activeElement).toBe(project);
  project.click();
  flush();
  (await screen.findByRole("menuitem", { name: "src" })).click();
  flush();
  expect(onCd).toHaveBeenCalledWith("/home/dev/project/src");
  expect(view.getByRole("button", { name: "project" })).toBeDefined();
  setCwd("/home/dev/project/src");
  setPrivateActive(false);
  flush();
  expect(view.getByRole("button", { name: "src" })).toBeDefined();
  expect(view.queryByRole("button", { name: "Open AI agent" })).toBeNull();
});

it("queries WSL distros on demand and routes workspace selection through the supplied action", async () => {
  native.wslListDistros.mockResolvedValue([{ name: "Debian" }]);
  const onWorkspaceChange = vi.fn();
  const view = render(() => (
    <StatusBar
      cwd={null}
      home={null}
      privateActive={false}
      onCd={vi.fn()}
      onWorkspaceChange={onWorkspaceChange}
    />
  ));
  expect(native.wslListDistros).not.toHaveBeenCalled();
  view.getByRole("button", { name: "Workspace environment" }).click();
  flush();
  (await screen.findByRole("menuitem", { name: "WSL: Debian" })).click();
  expect(onWorkspaceChange).toHaveBeenCalledWith({
    kind: "wsl",
    distro: "Debian",
  });
});

it("puts every control of a phone behind one Status button", async () => {
  native.listSubdirs.mockResolvedValue([]);
  const view = render(() => (
    <StatusBar
      cwd="/home/dev/project"
      home="/home/dev"
      privateActive
      compact
      onCd={vi.fn()}
      environment={{ kind: "wsl", distro: "Debian" }}
      onWorkspaceChange={vi.fn()}
      onOpenProblems={vi.fn()}
      diagnostics={{ errors: 1, warnings: 0 }}
    />
  ));
  const status = await view.findByRole("button", { name: "Status: project · Private" });
  expect(view.getAllByRole("button")).toEqual([status]);
  const panel = () => view.queryByRole("group", { name: "Status" });
  const toggle = () => {
    fireEvent.click(status);
    flush();
  };
  toggle();
  expect(status.getAttribute("aria-controls")).toBe(panel()?.id);
  // The panel shows the folder, so the bar does not repeat it.
  expect(status.textContent).toBe("Status");
  expect(status.getAttribute("aria-label")).toBe("Status: project · Private");
  expect(view.getByRole("button", { name: "Workspace environment" })).toBeDefined();
  expect(await view.findByRole("button", { name: "Host resources" })).toBeDefined();
  // A menu of the panel is outside of it and must not close it.
  fireEvent.click(view.getByRole("button", { name: "project" }));
  flush();
  fireEvent.pointerDown(await screen.findByRole("menu"));
  flush();
  expect(panel()).toBeTruthy();
  fireEvent.keyDown(screen.getByRole("menu"), { key: "Escape" });
  flush();
  expect(panel()).toBeTruthy();
  fireEvent.keyDown(status, { key: "Escape" });
  flush();
  expect(panel()).toBeNull();
  expect(document.activeElement).toBe(status);
  expect(status.textContent).toBe("project · Private");
  toggle();
  fireEvent.pointerDown(document.body);
  flush();
  expect(panel()).toBeNull();
  // Problems open somewhere else, so the panel leaves.
  toggle();
  fireEvent.click(await view.findByRole("button", { name: "Open problems panel" }));
  flush();
  expect(panel()).toBeNull();
});

it("gives a narrow bar to the current folder and keeps the others in the menu", () => {
  render(() => (
    <StatusBar cwd="/srv/project" home="/home/dev" onCd={vi.fn()} privateActive={false} />
  ));
  const crumbs = screen.getByRole("navigation", { name: "breadcrumb" });
  expect(
    [...crumbs.querySelectorAll("li")]
      .filter((item) => !item.classList.contains("max-md:hidden"))
      .map((item) => item.textContent)
      .filter(Boolean),
  ).toEqual(["project"]);
  fireEvent.click(screen.getByRole("button", { name: "Show hidden folders" }));
  flush();
  expect(
    screen.getAllByRole("menuitem").map((item) => item.textContent),
  ).toEqual(["/", "srv"]);
});
