import type { ScmSummary_Serialize } from "@/core/commands";
import { Icon } from "@/ui/icon";
import { ArrowUp01Icon } from "@hugeicons/core-free-icons";
import {
  createEffect,
  createSignal,
  createUniqueId,
  type Element,
  Show,
} from "solid-js";
import { gitBranchView } from "./lib/gitBranch";

/** The status bar of a phone: one button, and the same controls in a panel above it. */
export function PhoneStatus(props: {
  folder: string | null;
  summary?: ScmSummary_Serialize | null;
  private: boolean;
  children: () => Element;
}) {
  const id = createUniqueId();
  const [open, setOpen] = createSignal(false);
  let root: HTMLElement | undefined;
  let button: HTMLButtonElement | undefined;
  const text = () =>
    [
      props.folder?.replace(/[\\/]+$/, "").split(/[\\/]/).pop() ||
        props.folder ||
        "No folder",
      props.summary && gitBranchView(props.summary)?.label,
      props.private && "Private",
    ]
      .filter(Boolean)
      .join(" · ");
  createEffect(open, (shown) => {
    if (!shown) return;
    const press = (event: Event) => {
      const at = event.target;
      // The menus and cards of these controls are outside the panel.
      if (
        at instanceof window.Element &&
        !root?.contains(at) &&
        !at.closest("[role=menu], [role=dialog]")
      )
        setOpen(false);
    };
    document.addEventListener("pointerdown", press, true);
    return () => document.removeEventListener("pointerdown", press, true);
  });
  return (
    <footer
      ref={root}
      class="relative z-30 shrink-0 bg-koma-panel text-[11px] text-koma-dim"
      style={{
        height: "max(2.25rem, calc(1.75rem + env(safe-area-inset-bottom)))",
      }}
      onKeyDown={(event) => {
        if (event.key !== "Escape" || event.defaultPrevented || !open()) return;
        event.preventDefault();
        setOpen(false);
        button?.focus();
      }}
    >
      <button
        ref={button}
        type="button"
        aria-label={`Status: ${text()}`}
        aria-expanded={open() ? "true" : "false"}
        aria-controls={open() ? id : undefined}
        class="flex size-full items-center gap-2 px-3 outline-none focus-visible:inset-ring-2 focus-visible:inset-ring-koma-accent"
        style={{ "padding-bottom": "env(safe-area-inset-bottom)" }}
        onClick={() => setOpen((shown) => !shown)}
      >
        {/* Open, the panel above already says where you are. */}
        <span class="min-w-0 truncate">{open() ? "Status" : text()}</span>
        <Icon
          icon={ArrowUp01Icon}
          size={12}
          class={`ml-auto shrink-0 ${open() ? "rotate-180" : ""}`}
        />
      </button>
      <Show when={open()}>
        <div
          id={id}
          role="group"
          aria-label="Status"
          class="phone-status absolute inset-x-0 bottom-full flex flex-col gap-4 border-y border-koma-border bg-koma-panel p-2"
          onClick={(event) => {
            if (
              event.target instanceof window.Element &&
              event.target.closest("[data-leaves-status]")
            )
              setOpen(false);
          }}
        >
          {props.children()}
        </div>
      </Show>
    </footer>
  );
}
