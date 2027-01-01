import { readFileSync } from "node:fs";
import { Header } from "@/features/header/Header";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@solidjs/testing-library";
import { createSignal, flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";

const native = vi.hoisted(() => ({
  agentAcknowledge: vi.fn().mockResolvedValue(null),
  agentHooksStatus: vi.fn().mockResolvedValue(false),
}));

vi.mock("@/core/commands", () => ({ commands: native }));
vi.mock("@/core/platform", () => ({
  IS_MAC: true,
  USE_CUSTOM_WINDOW_CONTROLS: false,
}));

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

it("dispatches toolbar actions and manages compact search focus and navigation", async () => {
  const onToggleSidebar = vi.fn();
  const onOpenCommandPalette = vi.fn();
  const onOpenSettings = vi.fn();
  const registerSearchFocus = vi.fn();
  const searchTarget = {
    kind: "terminal" as const,
    setQuery: vi.fn(),
    clearQuery: vi.fn(),
    findNext: vi.fn(),
    findPrevious: vi.fn(),
    focus: vi.fn(),
  };
  let observerCallback: ResizeObserverCallback | undefined;
  const disconnect = vi.fn();
  class Observer {
    constructor(callback: ResizeObserverCallback) {
      observerCallback = callback;
    }
    observe = vi.fn();
    unobserve = vi.fn();

    disconnect = disconnect;
  }
  vi.stubGlobal("ResizeObserver", Observer);

  const view = render(() => (
    <Header
      onToggleSidebar={onToggleSidebar}
      onOpenCommandPalette={onOpenCommandPalette}
      onOpenSettings={onOpenSettings}
      onActivateAgent={vi.fn()}
      renderTabs={(compact) => (
        <span>{compact() ? "Compact tabs" : "Tabs"}</span>
      )}
      searchTarget={searchTarget}
      registerSearchFocus={registerSearchFocus}
    />
  ));
  view.getByRole("button", { name: "Toggle sidebar" }).click();
  view.getByRole("button", { name: "Command palette" }).click();
  view.getByRole("button", { name: "Settings" }).click();
  expect(onToggleSidebar).toHaveBeenCalledOnce();
  expect(onOpenCommandPalette).toHaveBeenCalledOnce();
  expect(onOpenSettings).toHaveBeenCalledOnce();

  expect(view.getByText("Tabs")).toBeDefined();
  observerCallback?.(
    [{ contentRect: { width: 352 } } as ResizeObserverEntry],
    new Observer(vi.fn()),
  );
  flush();
  expect(view.getByText("Compact tabs")).toBeDefined();
  expect(view.getByRole("button", { name: "Command palette" })).toBeDefined();
  expect(view.getByRole("button", { name: "Settings" })).toBeDefined();
  expect(view.queryByRole("textbox")).toBeNull();

  view.getByRole("button", { name: "Search" }).click();
  flush();
  const field = view.getByRole("textbox", { name: "Search" });
  await waitFor(() => expect(document.activeElement).toBe(field));
  fireEvent.input(field, { target: { value: "git" } });
  flush();
  expect(searchTarget.setQuery).toHaveBeenCalledWith("git");
  fireEvent.keyDown(field, { key: "Enter" });
  fireEvent.keyDown(field, { key: "Enter", shiftKey: true });
  expect(searchTarget.findNext).toHaveBeenCalledWith("git");
  expect(searchTarget.findPrevious).toHaveBeenCalledWith("git");
  fireEvent.keyDown(field, { key: "Escape" });
  flush();
  expect(searchTarget.clearQuery).toHaveBeenCalledOnce();
  expect(searchTarget.focus).toHaveBeenCalledOnce();
  expect(view.queryByRole("textbox")).toBeNull();
  expect(registerSearchFocus).toHaveBeenCalledWith(expect.any(Function));
  view.unmount();
  expect(registerSearchFocus).toHaveBeenLastCalledWith(undefined);
  expect(disconnect).toHaveBeenCalledOnce();
});

it("shows the search as an icon at full width, and keeps it open only with text", async () => {
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  let focusSearch: (() => void) | undefined;
  const view = render(() => (
    <Header
      onToggleSidebar={vi.fn()}
      onActivateAgent={vi.fn()}
      renderTabs={() => null}
      registerSearchFocus={(focus) => {
        focusSearch = focus;
      }}
    />
  ));
  expect(view.queryByRole("textbox")).toBeNull();
  // The shortcut opens it with the cursor in it.
  focusSearch?.();
  flush();
  const field = () => view.getByRole("textbox", { name: "Search" });
  await waitFor(() => expect(document.activeElement).toBe(field()));
  fireEvent.input(field(), { target: { value: "git" } });
  flush();
  fireEvent.blur(field());
  flush();
  expect((field() as HTMLInputElement).value).toBe("git");
  fireEvent.input(field(), { target: { value: "" } });
  flush();
  fireEvent.blur(field());
  flush();
  expect(view.queryByRole("textbox")).toBeNull();
});

it("renders the Agents button left of Settings at every width", () => {
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  const view = render(() => (
    <Header
      onToggleSidebar={vi.fn()}
      onOpenSettings={vi.fn()}
      onActivateAgent={vi.fn()}
      renderTabs={() => null}
      agentsButton={(compact) => (
        <span data-testid="agents-button" data-compact={String(compact())}>
          Agents
        </span>
      )}
    />
  ));
  const agents = view.getByTestId("agents-button");
  const settings = view.getByRole("button", { name: "Settings" });
  expect(
    agents.compareDocumentPosition(settings) & Node.DOCUMENT_POSITION_FOLLOWING,
  ).toBeTruthy();
  expect(agents.getAttribute("data-compact")).toBe("false");
});

it("uses the Rust badge, acknowledges history and activates a notification", async () => {
  const onActivate = vi.fn();
  const [badge, setBadge] = createSignal(11);
  const view = render(() => (
    <Header
      onToggleSidebar={vi.fn()}
      onOpenCommandPalette={vi.fn()}
      onOpenSettings={vi.fn()}
      onActivateAgent={onActivate}
      renderTabs={() => null}
      agents={{
        activeCount: 0,
        waitingCount: 0,
        unreadCount: 11,
        badge: badge(),
        attentionQueue: [],
        awaySince: null,
        mutedAgents: [],
        history: [
          {
            id: "finished",
            at: Date.now(),
            read: false,
            agent: "claude",
            source: "terminal",
            tabId: 2,
            leafId: 3,
            title: "Finished",
            kind: "finished",
            group: "new",
            muted: false,
          },
        ],
      }}
    />
  ));
  const bell = view.getByRole("button", { name: "Agent notifications" });
  // Results get a dot; only what needs the person has a number.
  expect(bell.title).toBe("Agent notifications · 11 finished");
  expect(bell.querySelector("span")?.textContent).toBe("");
  bell.click();
  flush();
  expect(native.agentAcknowledge).toHaveBeenCalledWith({
    kind: "read-history",
  });
  const row = await screen.findByRole("button", {
    name: /Claude Code finished/,
  });
  setBadge(0);
  flush();
  expect(view.queryByText("9+")).toBeNull();
  expect(screen.getByRole("button", { name: /Claude Code finished/ })).toBe(
    row,
  );
  screen.getByRole("button", { name: "Clear history" }).click();
  expect(native.agentAcknowledge).toHaveBeenCalledWith({
    kind: "clear-history",
  });
  screen.getByRole("button", { name: /Claude Code finished/ }).click();
  flush();
  expect(onActivate).toHaveBeenCalledWith(2, 3);
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(document.activeElement).toBe(bell);
});

it.each([320, 340])(
  "keeps tools and keyboard search reachable at %i px",
  async (width) => {
    const settings = vi.fn();
    const palette = vi.fn();
    let search: (() => void) | undefined;
    vi.stubGlobal(
      "ResizeObserver",
      class {
        private notify: ResizeObserverCallback;
        constructor(notify: ResizeObserverCallback) {
          this.notify = notify;
        }
        observe(el: Element) {
          if (el.hasAttribute("data-tauri-drag-region"))
            this.notify(
              [{ contentRect: { width } } as ResizeObserverEntry],
              this,
            );
        }
        unobserve() {}
        disconnect() {}
      },
    );
    render(() => (
      <Header
        onToggleSidebar={vi.fn()}
        onActivateAgent={vi.fn()}
        onOpenSettings={settings}
        onOpenCommandPalette={palette}
        registerSearchFocus={(fn) => {
          search = fn;
        }}
        renderTabs={() => <span>Main tabs</span>}
        agentsButton={() => width === 320 && <span>Coordinator</span>}
      />
    ));
    const button = (name: string) => screen.getByRole("button", { name });
    const tools = await screen.findByRole("button", {
      name: "Search and tools",
    });
    expect(button("Toggle sidebar")).toBeDefined();
    expect(button("Agent notifications")).toBeDefined();
    expect(!!screen.queryByText("Coordinator")).toBe(width === 320);
    expect(screen.queryByRole("button", { name: "Settings" })).toBeNull();
    expect(tools.getAttribute("aria-expanded")).toBe("false");
    search?.();
    const field = await screen.findByRole("textbox", { name: "Search" });
    await waitFor(() => expect(document.activeElement).toBe(field));
    expect(tools.getAttribute("aria-expanded")).toBe("true");
    expect(tools.getAttribute("aria-controls")).toBe(
      screen.getByRole("dialog").id,
    );
    fireEvent.input(field, { target: { value: "hello" } });
    flush();
    button("Clear search").click();
    flush();
    expect((field as HTMLInputElement).value).toBe("");
    fireEvent.keyDown(field, { key: "Escape" });
    await waitFor(() => expect(document.activeElement).toBe(tools));
    tools.click();
    (await screen.findByRole("button", { name: "Settings" })).click();
    flush();
    expect(settings).toHaveBeenCalledOnce();
    expect(palette).not.toHaveBeenCalled();
    expect(screen.queryByRole("dialog")).toBeNull();
    tools.click();
    (await screen.findByRole("button", { name: "Command palette" })).click();
    flush();
    expect(palette).toHaveBeenCalledOnce();
    expect(screen.queryByRole("dialog")).toBeNull();
  },
);

it("reserves a title and a separate new-tab button inside the phone bar", () => {
  const headerCss = readFileSync(
    `${import.meta.dirname}/../header.css`,
    "utf8",
  );
  const paneCss = readFileSync(
    `${import.meta.dirname}/../../panes/panes.css`,
    "utf8",
  );
  const phone = headerCss.split("@media (width < 40rem)")[1];
  expect(phone).toContain("height: 44px");
  expect(phone).toContain("min-width: 112px");
  // One density for mouse and touch: only zen changes the 29 px row.
  expect(paneCss.match(/--card-bar: [^;]+/g)).toEqual([
    "--card-bar: 29px",
    "--card-bar: 0px",
  ]);
  expect(paneCss).toContain("--hit-height: calc(var(--card-bar) - 1px)");
  expect(headerCss).not.toContain("pointer: coarse");
  expect(paneCss).toMatch(
    /\[data-cards="phone"\] \[data-tab-strip="card"\]\s*\{\s*scroll-padding-inline-end: 42px/,
  );
  expect(paneCss).toMatch(
    /\[data-cards="phone"\] \[data-tab-id\]\.tyller-tab-in\s*\{\s*animation: none/,
  );
  expect(paneCss).not.toContain("font-weight: 700");
  expect(paneCss).not.toMatch(/\[data-tab-pill\][^{]*\{[^}]*height: 44px/);
});
