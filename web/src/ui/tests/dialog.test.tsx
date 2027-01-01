import {
  AlertDialog as TyllerAlertDialog,
  Dialog as TyllerDialog,
} from "@/ui/dialog";
import { quietSolid } from "@/ui/tests/quietSolid";
import * as AlertDialog from "@kobalte/core/alert-dialog";
import * as Dialog from "@kobalte/core/dialog";
import { fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { createSignal, flush, Show } from "solid-js";
import { expect, it, vi } from "vitest";

it.each([
  ["dialog", Dialog],
  ["alertdialog", AlertDialog],
] as const)(
  "gates Kobalte %s focus, dismissal and teardown",
  async (role, api) => {
    const scrollTo = vi.spyOn(window, "scrollTo").mockImplementation(() => {});
    try {
      await quietSolid(async () => {
        const {
          Root,
          Trigger,
          Portal,
          Overlay,
          Content,
          Title,
          Description,
          CloseButton,
        } = api;
        const confirm = vi.fn();
        const ui = render(() => (
          <Root>
            <Trigger>Open</Trigger>
            <Portal>
              <Overlay data-testid="overlay" />
              <Content>
                <Title>Confirmation</Title>
                <Description>Confirm the operation</Description>
                <CloseButton aria-label="Cancel">Cancel</CloseButton>
                <CloseButton aria-label="Confirm" onClick={confirm}>
                  Confirm
                </CloseButton>
              </Content>
            </Portal>
          </Root>
        ));
        const trigger = screen.getByRole("button", { name: "Open" });
        const modal = () => screen.queryByRole(role, { name: "Confirmation" });
        const cancel = () => screen.getByRole("button", { name: "Cancel" });
        const open = async () => {
          trigger.focus();
          fireEvent.click(trigger);
          flush();
          await waitFor(() => {
            expect(modal()).toBeTruthy();
            expect(document.activeElement).toBe(cancel());
          });
        };
        const closed = async () => {
          flush();
          await waitFor(() => {
            expect(modal()).toBeNull();
            expect(document.activeElement).toBe(trigger);
          });
        };
        try {
          await open();
          fireEvent.keyDown(cancel(), { key: "Tab", shiftKey: true });
          const action = screen.getByRole("button", { name: "Confirm" });
          expect(document.activeElement).toBe(action);
          fireEvent.click(action);
          await closed();
          expect(confirm).toHaveBeenCalledOnce();

          await open();
          fireEvent.keyDown(cancel(), { key: "Escape" });
          await closed();

          await open();
          await new Promise((resolve) => setTimeout(resolve, 0));
          fireEvent.pointerDown(screen.getByTestId("overlay"), {
            button: 0,
            pointerType: "mouse",
          });
          await closed();

          await open();
        } finally {
          ui.unmount();
          flush();
        }
        expect(modal()).toBeNull();
        expect(document.body.style.pointerEvents).toBe("");
      });
    } finally {
      scrollTo.mockRestore();
    }
  },
);

it.each([
  ["dialog", TyllerDialog],
  ["alertdialog", TyllerAlertDialog],
] as const)(
  "animates a closed %s while releasing Escape and focus to the dialog below",
  async (role, UpperDialog) => {
    const scrollTo = vi.spyOn(window, "scrollTo").mockImplementation(() => {});
    vi.stubGlobal(
      "matchMedia",
      vi.fn(() => ({ matches: false })),
    );
    try {
      await quietSolid(async () => {
        const [lower, setLower] = createSignal(true);
        const [upper, setUpper] = createSignal(false);
        const closeLower = vi.fn(() => setLower(false));
        const closeUpper = vi.fn(() => setUpper(false));
        const view = render(() => (
          <>
            <Show when={lower()}>
              <TyllerDialog title="Lower" onDismiss={closeLower}>
                <button type="button" onClick={() => setUpper(true)}>
                  Open upper
                </button>
              </TyllerDialog>
            </Show>
            <Show when={upper()}>
              <UpperDialog
                title="Upper"
                description="Upper description"
                onDismiss={closeUpper}
              >
                <div data-test-scroll="">
                  <button type="button">Upper action</button>
                </div>
              </UpperDialog>
            </Show>
          </>
        ));
        try {
          const opener = await screen.findByRole("button", {
            name: "Open upper",
          });
          opener.focus();
          fireEvent.click(opener);
          const action = await screen.findByRole("button", {
            name: "Upper action",
          });
          await waitFor(() => expect(document.activeElement).toBe(action));
          const scroller = action.parentElement;
          if (!scroller) throw new Error("Missing scroll container");
          scroller.scrollTop = 42;
          scroller.scrollLeft = 7;
          fireEvent.scroll(scroller);

          fireEvent.keyDown(action, { key: "Escape" });
          flush();
          expect(closeUpper).toHaveBeenCalledOnce();
          expect(screen.queryByRole(role, { name: "Upper" })).toBeNull();

          const visual = document.querySelector<HTMLElement>(
            `[aria-hidden="true"][inert] [data-slot="${role === "dialog" ? "dialog" : "alert-dialog"}-content"][data-closed]`,
          );
          if (!visual) throw new Error("Missing exit surface");
          expect(visual.textContent).toContain("Upper");
          expect(visual.style.pointerEvents).toBe("none");
          const exitingScroller = visual.querySelector("[data-test-scroll]");
          expect(exitingScroller?.scrollTop).toBe(42);
          expect(exitingScroller?.scrollLeft).toBe(7);
          await waitFor(() => expect(document.activeElement).toBe(opener));

          fireEvent.keyDown(opener, { key: "Escape" });
          flush();
          expect(closeLower).toHaveBeenCalledOnce();
          expect(screen.queryByRole("dialog", { name: "Lower" })).toBeNull();

          fireEvent.animationEnd(visual);
          expect(visual.isConnected).toBe(false);
          await waitFor(() =>
            expect(document.querySelector("[inert] [data-closed]")).toBeNull(),
          );
        } finally {
          view.unmount();
        }
      });
    } finally {
      scrollTo.mockRestore();
      vi.unstubAllGlobals();
    }
  },
);

it("keeps focus the user moved while the dialog's first focus is pending", async () => {
  const scrollTo = vi.spyOn(window, "scrollTo").mockImplementation(() => {});
  vi.stubGlobal(
    "matchMedia",
    vi.fn(() => ({ matches: true })),
  );
  const frames: FrameRequestCallback[] = [];
  vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => {
    frames.push(callback);
    return frames.length;
  });
  vi.stubGlobal("cancelAnimationFrame", vi.fn());
  try {
    await quietSolid(async () => {
      const view = render(() => (
        <TyllerDialog title="Edit agent" onDismiss={() => {}}>
          <input autofocus aria-label="Name" />
          <input aria-label="Model option" />
        </TyllerDialog>
      ));
      try {
        const model = (await screen.findByLabelText(
          "Model option",
        )) as HTMLInputElement;
        model.focus();
        expect(document.activeElement).toBe(model);
        for (let n = 0; n < 8 && frames.length; n++) frames.shift()?.(n);
        expect(document.activeElement).toBe(model);
      } finally {
        view.unmount();
      }
    });
  } finally {
    scrollTo.mockRestore();
    vi.unstubAllGlobals();
  }
});

it("focuses the first field when an outside input holds focus", async () => {
  const scrollTo = vi.spyOn(window, "scrollTo").mockImplementation(() => {});
  vi.stubGlobal(
    "matchMedia",
    vi.fn(() => ({ matches: true })),
  );
  const frames: FrameRequestCallback[] = [];
  vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => {
    frames.push(callback);
    return frames.length;
  });
  vi.stubGlobal("cancelAnimationFrame", vi.fn());
  try {
    await quietSolid(async () => {
      const view = render(() => (
        <>
          <input aria-label="Outside" />
          <TyllerDialog title="Edit agent" onDismiss={() => {}}>
            <input autofocus aria-label="Name" />
          </TyllerDialog>
        </>
      ));
      try {
        const outside = screen.getByLabelText("Outside") as HTMLInputElement;
        const name = await screen.findByLabelText("Name");
        outside.focus();
        expect(document.activeElement).toBe(outside);
        for (let n = 0; n < 8 && frames.length; n++) frames.shift()?.(n);
        expect(document.activeElement).toBe(name);
      } finally {
        view.unmount();
      }
    });
  } finally {
    scrollTo.mockRestore();
    vi.unstubAllGlobals();
  }
});

it("tears down a dialog immediately when reduced motion is enabled", async () => {
  const scrollTo = vi.spyOn(window, "scrollTo").mockImplementation(() => {});
  vi.stubGlobal(
    "matchMedia",
    vi.fn(() => ({ matches: true })),
  );
  try {
    await quietSolid(async () => {
      const [open, setOpen] = createSignal(true);
      const view = render(() => (
        <Show when={open()}>
          <TyllerDialog title="Reduced motion" onDismiss={() => setOpen(false)}>
            <button type="button">Dialog action</button>
          </TyllerDialog>
        </Show>
      ));
      try {
        const action = await screen.findByRole("button", {
          name: "Dialog action",
        });
        fireEvent.keyDown(action, { key: "Escape" });
        flush();
        expect(
          document.querySelector('[data-slot="dialog-content"]'),
        ).toBeNull();
      } finally {
        view.unmount();
      }
    });
  } finally {
    scrollTo.mockRestore();
    vi.unstubAllGlobals();
  }
});

it("keeps Tab inside when the last control is disabled", async () => {
  const view = render(() => (
    <>
      <button type="button">Behind</button>
      <TyllerDialog title="Edges" showCloseButton={false} onDismiss={() => {}}>
        <button type="button">First</button>
        <button type="button">Last</button>
        <button type="button" disabled>
          Off
        </button>
      </TyllerDialog>
    </>
  ));
  const first = await screen.findByRole("button", { name: "First" });
  const last = screen.getByRole("button", { name: "Last" });
  last.focus();
  expect(fireEvent.keyDown(last, { key: "Tab" })).toBe(false);
  expect(document.activeElement).toBe(first);
  expect(fireEvent.keyDown(first, { key: "Tab", shiftKey: true })).toBe(false);
  view.unmount();
});
