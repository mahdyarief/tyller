import { installWindowErrorLogging } from "@/core/windowErrors";
import { loadTerminalFeature } from "@/features/terminal";
import "@/app/styles/globals.css";
import { App } from "@/app/App";
import { commands } from "@/core/commands";
import { migratePalette } from "@/core/migratePalette";
import { ptyReconcile } from "@/core/ptyLifecycle";
import { ThemeProvider } from "@/features/theme";
import { render } from "@solidjs/web";
import { lazy } from "solid-js";

// Toaster is deferred: it is interactive chrome, not startup-critical.
// Lazy keeps sonner out of the eager startup graph (main budget).
const Toaster = lazy(async () => {
  const m = await import("@/ui/sonner");
  return { default: m.Toaster };
});
import { isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";

declare global {
  interface Window {
    __TYLLER_REMOTE__?: boolean;
    __TYLLER_REMOTE_READY__?: Promise<unknown>;
  }
}

async function start(root: HTMLElement) {
  // Remote browser context: never issue native boot/discovery commands.
  // Wait for the relay runtime to be ready (no swallowed failure), then
  // resolve the remote context and render the authorized app below. A
  // readiness failure throws so the caller's catch shows a recoverable
  // error instead of a blank page from an early return.
  if (typeof window !== "undefined" && window.__TYLLER_REMOTE__) {
    // The runtime keeps this pending while unassigned and resolves it
    // only after a Retry actually gains assigned spaces, so awaiting it
    // mounts the app right after a successful grant — no manual reload.
    await window.__TYLLER_REMOTE_READY__;
    if ((globalThis as { __TYLLER_UNASSIGNED__?: boolean }).__TYLLER_UNASSIGNED__)
      return;
  }
  const remoteContext =
    typeof window !== "undefined" && window.__TYLLER_REMOTE__
      ? await (await import("@/core/remoteResolve")).resolveRemoteWorkspace()
      : null;
  const remote = remoteContext !== null;
  let spaceWindowId: string | null = null;
  if (__TYLLER_BENCH__) {
    const { installBenchEarly } = await import("@/features/bench");
    await installBenchEarly();
  }
  const native = isTauri() && !remote;
  if (native) {
    const label = getCurrentWindow().label;
    if (label.startsWith("space-")) spaceWindowId = label.slice(6);
    else {
      void migratePalette().catch((error) =>
        console.error("Could not migrate palette and updater history", error),
      );
      // Boot, then reconcile. Mount is blocked on failure (the catch in the
      // caller shows a recoverable disconnected message); no shell is closed
      // or spawned here, and no eager subscription runs before reconcile.
      await commands.workspaceBoot();
      await ptyReconcile();
    }
  }
  const terminals = native
    ? (await loadTerminalFeature()).createTerminalFeature
    : undefined;
  // Remote monitoring pulls the tabs snapshot module; keep it out of the
  // native startup graph.
  const tabs = remote ? await import("@/web/tabs") : undefined;
  root.querySelector("#boot-loading")?.remove();
  render(
    () => (
      <ThemeProvider mainWindow>
        <App terminals={terminals} tabs={tabs} spaceWindowId={spaceWindowId} />
        <Toaster position="bottom-right" />
      </ThemeProvider>
    ),
    root,
  );
}

installWindowErrorLogging();
const root = document.getElementById("root");
if (root) {
  const desktop = isTauri() && !globalThis.__TYLLER_REMOTE__;
  const show = () => void getCurrentWindow().show().catch(console.error);
  if (desktop) {
    // Reveal a slow boot after the splash has painted. Fast boots and
    // failures use the existing post-render show below.
    requestAnimationFrame(() => {
      requestAnimationFrame(() => {
        if (root.querySelector("#boot-loading")) show();
      });
    });
  }
  void start(root)
    .catch((error: unknown) => {
      root.textContent = `Could not open workspace. ${(error as { message?: unknown })?.message ?? String(error)}`;
    })
    .finally(() => {
      if (!desktop) return;
      setTimeout(show, 50);
      setTimeout(show, 500);
    });
}
