import { cleanup, render, screen } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import { FileRowHoverCard, onWayToCard } from "../FileRowHoverCard";

describe("FileRowHoverCard DOM", () => {
  afterEach(() => cleanup());

  it("renders the row button as the trigger with no wrapper around it", () => {
    render(() => (
      <FileRowHoverCard path="/workspace/src/main.ts" name="main.ts" onOpenFile={() => {}}>
        {(triggerProps: any) => (
          <button type="button" data-testid="row-btn" {...triggerProps}>
            main.ts
          </button>
        )}
      </FileRowHoverCard>
    ));
    const btn = screen.getByTestId("row-btn");
    expect(btn.tagName).toBe("BUTTON");
    // no wrapper span around the trigger (direct element, like React asChild)
    expect(btn.parentElement?.tagName).not.toBe("SPAN");
  });

  it("renders an Open button that calls onOpenFile with the path", async () => {
    const onOpenFile = vi.fn();
    const { unmount } = render(() => (
      <FileRowHoverCard path="/workspace/src/main.ts" name="main.ts" onOpenFile={onOpenFile} forceMount>
        {(triggerProps: any) => (
          <button type="button" {...triggerProps}>
            main.ts
          </button>
        )}
      </FileRowHoverCard>
    ));
    await Promise.resolve();
    const openBtn = Array.from(document.querySelectorAll("button")).find((b) => b.textContent === "Open");
    expect(openBtn).toBeTruthy();
    openBtn!.click();
    expect(onOpenFile).toHaveBeenCalledWith("/workspace/src/main.ts");
    unmount();
  });

  it("shows the git status label for a modified file", () => {
    render(() => (
      <FileRowHoverCard
        path="/workspace/src/main.ts"
        name="main.ts"
        gitStatusCode="M"
        onOpenFile={() => {}}
        forceMount
      >
        {(triggerProps: any) => (
          <button type="button" {...triggerProps}>
            main.ts
          </button>
        )}
      </FileRowHoverCard>
    ));
    expect(document.body.textContent).toContain("Modified");
  });

  it("blur when pointer is not over row does not get cancelled by our handler", () => {
    render(() => (
      <div>
        <FileRowHoverCard path="/workspace/src/main.ts" name="main.ts" onOpenFile={() => {}}>
          {(triggerProps: any) => (
            <button type="button" data-testid="row-btn" {...triggerProps}>
              main.ts
            </button>
          )}
        </FileRowHoverCard>
        <button type="button" data-testid="outside">outside</button>
      </div>
    ));
    const btn = screen.getByTestId("row-btn");
    const outside = screen.getByTestId("outside");

    const blurEv = new FocusEvent("blur", { bubbles: true, relatedTarget: outside, cancelable: true });
    let immediateStopped = false;
    const origStop = blurEv.stopImmediatePropagation.bind(blurEv);
    blurEv.stopImmediatePropagation = () => { immediateStopped = true; origStop(); };
    btn.dispatchEvent(blurEv);
    expect(immediateStopped).toBe(false);
  });

  it("stays closed when a tap focuses the row", () => {
    vi.useFakeTimers();
    render(() => (
      <FileRowHoverCard path="/workspace/a.ts" name="a.ts" onOpenFile={() => {}}>
        {(triggerProps: any) => <button type="button" {...triggerProps}>a.ts</button>}
      </FileRowHoverCard>
    ));
    const row = screen.getByText("a.ts");
    vi.spyOn(row, "matches").mockReturnValue(false);
    row.dispatchEvent(new PointerEvent("pointerenter", { pointerType: "touch" }));
    row.focus();
    vi.advanceTimersByTime(1000);
    expect(document.body.textContent).not.toContain("/workspace/a.ts");
    vi.useRealTimers();
  });

  describe("resting the pointer on a row", () => {
    const pointer = (type: string, target: Element) =>
      target.dispatchEvent(
        new PointerEvent(type, { bubbles: true, pointerType: "mouse" }),
      );
    const shown = () => document.body.textContent?.includes("/workspace/src");
    const open = async () => {
      vi.useFakeTimers();
      render(() => (
        <FileRowHoverCard path="/workspace/src/a.ts" name="a.ts" onOpenFile={() => {}}>
          {(triggerProps: any) => (
            <button type="button" data-testid="row-btn" {...triggerProps}>
              a.ts
            </button>
          )}
        </FileRowHoverCard>
      ));
      const row = screen.getByTestId("row-btn");
      pointer("pointerenter", row);
      await vi.advanceTimersByTimeAsync(300);
      expect(shown()).toBe(false);
      await vi.advanceTimersByTimeAsync(100);
      return row;
    };
    afterEach(() => {
      vi.useRealTimers();
    });

    // Kobalte's HoverCard throws here, which blanks the explorer for a frame.
    it("opens the card and keeps the row", async () => {
      const row = await open();
      expect(shown()).toBe(true);
      expect(row.isConnected).toBe(true);
    });

    it("stays over the card and closes after the pointer has left", async () => {
      await open();
      const card = Array.from(document.querySelectorAll("button")).find(
        (button) => button.textContent === "Open",
      )!;
      pointer("pointermove", document.body);
      await vi.advanceTimersByTimeAsync(60);
      pointer("pointermove", card);
      await vi.advanceTimersByTimeAsync(300);
      expect(shown()).toBe(true);
      pointer("pointermove", document.body);
      await vi.advanceTimersByTimeAsync(300);
      expect(shown()).toBe(false);
    });

    it("closes for the context menu", async () => {
      const row = await open();
      pointer("contextmenu", row);
      await vi.advanceTimersByTimeAsync(50);
      expect(shown()).toBe(false);
    });
  });

  it("keeps the way from the row to the card free, on both sides", () => {
    const row = new DOMRect(100, 100, 200, 24);
    const right = new DOMRect(308, 100, 288, 90);
    expect(onWayToCard(row, right, 304, 110)).toBe(true);
    expect(onWayToCard(row, right, 290, 140)).toBe(true);
    expect(onWayToCard(row, right, 210, 140)).toBe(false);
    expect(onWayToCard(row, right, 150, 110)).toBe(false);
    const left = new DOMRect(-196, 100, 288, 90);
    expect(onWayToCard(row, left, 96, 110)).toBe(true);
    expect(onWayToCard(row, left, 304, 110)).toBe(false);
  });
});
