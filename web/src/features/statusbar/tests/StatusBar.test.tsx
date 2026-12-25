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

it("compact keeps the breadcrumb, dev servers and environment, as the React bar did", async () => {
  native.listSubdirs.mockResolvedValue([]);
  const view = render(() => (
    <StatusBar
      cwd="/home/dev/project"
      home="/home/dev"
      privateActive
      compact
      spaceName="Mobile app"
      onCd={vi.fn()}
      devServers={[{ port: 3000, url: "http://localhost:3000", host: null }]}
      environment={{ kind: "wsl", distro: "Debian" }}
      onWorkspaceChange={vi.fn()}
      diagnostics={{ errors: 1, warnings: 0 }}
    />
  ));
  expect(view.queryByText("Mobile app")).toBeNull();
  expect(view.getByRole("button", { name: "Workspace environment" })).toBeDefined();
  expect(await view.findByRole("button", { name: "Host resources" })).toBeDefined();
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
