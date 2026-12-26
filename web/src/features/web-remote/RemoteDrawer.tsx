import { SidebarRail, type SidebarView } from "@/features/sidebar";
import type { JSX } from "@solidjs/web";
import { createEffect, onCleanup, Show } from "solid-js";

type View = SidebarView;

/** Left sheet for /app/ on a phone (§8.2). */
export function RemoteDrawer(props: {
  open: boolean;
  onClose: () => void;
  view: View;
  agentsEnabled?: boolean;
  onView: (view: View) => void;
  changedCount?: number;
  problemCount?: number;
  children: JSX.Element;
}) {
  let sheet!: HTMLDivElement;
  let returnFocus: HTMLElement | null = null;

  const onKey = (event: KeyboardEvent) => {
    if (!props.open || sheet?.querySelector("dialog[open]")) return;
    if (event.key === "Escape") {
      event.preventDefault();
      props.onClose();
      return;
    }
    if (event.key !== "Tab" || !sheet) return;
    const focusable = [
      ...sheet.querySelectorAll<HTMLElement>(
        'button, [href], input, select, textarea, [tabindex]:not([tabindex="-1"])',
      ),
    ].filter((el) => !el.hasAttribute("disabled") && el.offsetParent !== null);
    if (focusable.length === 0) {
      event.preventDefault();
      sheet.focus();
      return;
    }
    const first = focusable[0];
    const last = focusable[focusable.length - 1];
    const active = document.activeElement;
    if (event.shiftKey && (active === first || active === sheet)) {
      event.preventDefault();
      last.focus();
    } else if (!event.shiftKey && active === last) {
      event.preventDefault();
      first.focus();
    }
  };

  createEffect(() => props.open, (open) => {
    if (!open) {
      const previous = returnFocus;
      returnFocus = null;
      if (previous?.isConnected) previous.focus();
      return;
    }
    const active = document.activeElement;
    if (active instanceof HTMLElement && active !== document.body)
      returnFocus = active;
    queueMicrotask(() => sheet?.focus());
  });

  if (typeof window !== "undefined") {
    window.addEventListener("keydown", onKey);
    onCleanup(() => window.removeEventListener("keydown", onKey));
  }

  return (
    <Show when={props.open}>
      <div class="absolute inset-0 z-30 flex">
        <div
          data-testid="remote-drawer-backdrop"
          class="absolute inset-0 bg-black/40"
          onClick={() => props.onClose()}
        />
        <div
          ref={sheet}
          role="dialog"
          aria-modal="true"
          aria-label="Sidebar"
          tabindex={-1}
          style={{ "padding-left": "env(safe-area-inset-left)" }}
          class="relative flex h-full w-[85vw] max-w-80 flex-col border-r border-border bg-frame pl-2 pr-0.5 shadow-xl outline-none"
        >
          <div class="min-h-0 flex-1">{props.children}</div>
          <SidebarRail
            agentsEnabled={props.agentsEnabled}
            view={props.view}
            onSelect={(view) => {
              props.onView(view);
              if (view !== "agents" && view !== "diagrams" && view !== "mind-maps")
                props.onClose();
            }}
            changedCount={props.changedCount}
            problemCount={props.problemCount}
            desktop
          />
        </div>
      </div>
    </Show>
  );
}
