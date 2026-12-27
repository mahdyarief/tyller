import { createSidebar, Sidebar } from "@/features/sidebar/Sidebar";
import { cleanup, fireEvent, render } from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

beforeEach(() => {
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockReturnValue(1000);
  localStorage.clear();
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

it("selects Mind maps next to Diagrams and persists the view", () => {
  const ui = render(() => (
    <Sidebar controller={createSidebar()} renderView={(view) => <div>{view}</div>}>
      <div />
    </Sidebar>
  ));
  const maps = ui.getByRole("button", { name: "Mind maps" });
  expect(maps.previousElementSibling).toBe(ui.getByRole("button", { name: "Diagrams" }));
  fireEvent.click(maps);
  flush();
  expect(ui.getByText("mind-maps")).toBeTruthy();
  expect(localStorage.getItem("tyller.sidebar.view")).toBe("mind-maps");
});

it("restores persisted view, collapse and width; saves only user width changes", async () => {
  vi.useFakeTimers();
  localStorage.setItem("tyller.sidebar.width", "310");
  localStorage.setItem("tyller.sidebar.collapsed", "1");
  localStorage.setItem("tyller.sidebar.view", "source-control");
  let controller!: ReturnType<typeof createSidebar>;
  const ui = render(() => {
    controller = createSidebar();
    return (
      <Sidebar
        controller={controller}
        changedCount={3}
        renderView={(view) => <div data-testid="view">{view}</div>}
      >
        <div>Workspace</div>
      </Sidebar>
    );
  });
  await Promise.resolve();
  flush();
  const separator = ui.getByRole("separator");
  expect(separator.getAttribute("aria-valuenow")).toBe("0");
  expect(
    ui
      .getByTestId("view")
      .closest("[aria-hidden]")
      ?.getAttribute("aria-hidden"),
  ).toBe("true");
  controller.toggle();
  flush();
  expect(ui.getByTestId("view").textContent).toBe("source-control");
  expect(separator.getAttribute("aria-valuenow")).toBe("31");
  expect(localStorage.getItem("tyller.sidebar.collapsed")).toBe("0");

  fireEvent.keyDown(separator, { key: "End" });
  flush();
  expect(separator.getAttribute("aria-valuenow")).toBe("48");
  expect(localStorage.getItem("tyller.sidebar.width")).toBe("310");
  await vi.advanceTimersByTimeAsync(200);
  expect(localStorage.getItem("tyller.sidebar.width")).toBe("480");

  const git = ui.getByRole("button", { name: "Git" });
  const files = ui.getByRole("button", { name: "Files" });
  expect(git.getAttribute("aria-description")).toBe("3");
  expect(git.getAttribute("aria-pressed")).toBe("true");
  fireEvent.click(files);
  flush();
  expect(files.getAttribute("aria-pressed")).toBe("true");
  expect(git.getAttribute("aria-pressed")).toBe("false");
  expect(localStorage.getItem("tyller.sidebar.view")).toBe("explorer");

  controller.toggle();
  flush();
  await vi.advanceTimersByTimeAsync(200);
  expect(localStorage.getItem("tyller.sidebar.collapsed")).toBe("1");
  expect(localStorage.getItem("tyller.sidebar.width")).toBe("480");
});

it("normalizes a stale stored view (panels/other) to explorer", async () => {
  for (const stale of ["panels", "other"]) {
    localStorage.setItem("tyller.sidebar.view", stale);
    let controller!: ReturnType<typeof createSidebar>;
    const ui = render(() => {
      controller = createSidebar();
      return (
        <Sidebar
          controller={controller}
          renderView={(view) => <div data-testid="view">{view}</div>}
        >
          <div>Workspace</div>
        </Sidebar>
      );
    });
    flush();
    expect(ui.getByTestId("view").textContent).toBe("explorer");
    cleanup();
  }
});

it("reveals Files and restores the preceding focus on repeated explorer focus", async () => {
  localStorage.setItem("tyller.sidebar.collapsed", "1");
  localStorage.setItem("tyller.sidebar.view", "source-control");
  let explorer!: HTMLButtonElement;
  let controller!: ReturnType<typeof createSidebar>;
  const ui = render(() => {
    controller = createSidebar(() => ({
      focus: () => explorer.focus(),
      isFocused: () => document.activeElement === explorer,
    }));
    return (
      <Sidebar
        controller={controller}
        renderView={(view) =>
          view === "explorer" ? (
            <button ref={explorer} type="button">
              Explorer
            </button>
          ) : (
            <div>Git panel</div>
          )
        }
      >
        <button type="button">Pane</button>
      </Sidebar>
    );
  });
  await Promise.resolve();
  flush();
  const pane = ui.getByRole("button", { name: "Pane" });
  pane.focus();
  controller.toggleExplorerFocus();
  flush();
  await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
  expect(document.activeElement).toBe(
    ui.getByRole("button", { name: "Explorer" }),
  );
  controller.toggleExplorerFocus();
  expect(document.activeElement).toBe(pane);
});

it("keeps the saved rail order when Terminals is enabled", () => {
  localStorage.setItem("tyller.sidebar.native", "agents,explorer,source-control");
  let controller!: ReturnType<typeof createSidebar>;
  const [enabled, setEnabled] = createSignal(false);
  const ui = render(() => {
    controller = createSidebar(undefined, enabled);
    return (
      <Sidebar
        controller={controller}
        renderView={(view) => <div data-testid="view">{view}</div>}
      >
        <div>Workspace</div>
      </Sidebar>
    );
  });
  flush();
  const icons = () =>
    [...ui.container.querySelectorAll("button[aria-pressed]")].map((b) =>
      b.getAttribute("aria-label"),
    );
  expect(icons()).toEqual(["Files", "Git"]);
  setEnabled(true);
  flush();
  expect(icons()).toEqual(["Terminals", "Files", "Git"]);
  // The icons stand at the side of the view, not under it.
  const rail = ui.getByRole("button", { name: "Files" }).parentElement!;
  expect(rail.className).toContain("flex-col");
  expect(rail.nextElementSibling?.contains(ui.getByTestId("view"))).toBe(true);
  // The saved view loads too.
  expect(ui.getByTestId("view").textContent).toBe("explorer");
});

it("shows the saved Terminals view only while orchestration is enabled", () => {
  localStorage.setItem("tyller.sidebar.view", "agents");
  let controller!: ReturnType<typeof createSidebar>;
  const [enabled, setEnabled] = createSignal(false);
  const ui = render(() => {
    controller = createSidebar(undefined, enabled);
    return (
      <Sidebar
        controller={controller}
        renderView={(view) => <div data-testid="view">{view}</div>}
      >
        <div>Workspace</div>
      </Sidebar>
    );
  });
  flush();
  expect(ui.getByTestId("view").textContent).toBe("explorer");
  setEnabled(true);
  flush();
  expect(ui.getByTestId("view").textContent).toBe("agents");
  expect(
    ui.getByRole("button", { name: "Terminals" }).getAttribute("aria-pressed"),
  ).toBe("true");
  setEnabled(false);
  flush();
  expect(ui.getByTestId("view").textContent).toBe("explorer");
});
