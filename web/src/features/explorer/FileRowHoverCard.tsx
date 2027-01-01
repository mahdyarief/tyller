import { Content, Portal, Root } from "@kobalte/core/popover";
import {
  createEffect,
  createSignal,
  type Element,
  onCleanup,
  Show,
} from "solid-js";

export type GitStatusCode = "M" | "A" | "D" | "U" | "R";

const GIT_STATUS_LABEL: Record<GitStatusCode, string> = {
  M: "Modified",
  A: "Added",
  D: "Deleted",
  U: "Untracked",
  R: "Renamed",
};

// Light colours keep 4.5:1 on the sidebar, hovered and selected rows (tests/gitColours.test.ts).
export const GIT_TEXT: Record<GitStatusCode, string> = {
  M: "text-[#7a5200] dark:text-amber-200/85",
  A: "text-[#136c44] dark:text-[#73C991]/90",
  U: "text-[#136c44] dark:text-[#73C991]/90",
  R: "text-[#0b62a8] dark:text-sky-300/85",
  D: "text-[#b4232c] dark:text-rose-200/80",
};

export function truncateMiddle(value: string, maxChars: number): string {
  const ELLIPSIS = "\u2026";
  if (maxChars <= 0) return "";
  if (value.length <= maxChars) return value;
  if (maxChars === 1) return ELLIPSIS;
  const keep = maxChars - 1;
  const head = Math.ceil(keep / 2);
  const tail = keep - head;
  return tail > 0
    ? `${value.slice(0, head)}${ELLIPSIS}${value.slice(-tail)}`
    : `${value.slice(0, head)}${ELLIPSIS}`;
}

export function gitStatusLabel(
  code: GitStatusCode | null | undefined,
): string | null {
  return code ? GIT_STATUS_LABEL[code] : null;
}

export function explorerGitTextClass(code: GitStatusCode): string {
  return GIT_TEXT[code];
}

export type FileRowHoverCardProps = {
  path: string;
  name: string;
  gitStatusCode?: GitStatusCode | null;
  gitignored?: boolean;
  onOpenFile: (path: string) => void;
  /** Test-only: force mount the hover card content. */
  forceMount?: boolean;
  /**
   * Render prop receiving the trigger props so the row button itself becomes
   * the trigger (no wrapper element, matching React's `asChild`).
   */
  children: (triggerProps: Record<string, unknown>) => Element;
};

const OPEN_DELAY_MS = 350;
const CLOSE_DELAY_MS = 120;

/** The way from the middle of the row to the near edge of the card. */
export function onWayToCard(
  row: DOMRect,
  card: DOMRect,
  x: number,
  y: number,
): boolean {
  const from = row.left + row.width / 2;
  const to = card.left >= from ? card.left : card.right;
  const part = (x - from) / (to - from);
  return (
    part >= 0 &&
    part <= 1 &&
    y >= row.top + (card.top - row.top) * part &&
    y <= row.bottom + (card.bottom - row.bottom) * part
  );
}

// Not Kobalte's HoverCard: 2.1.0 makes an effect inside an effect when it
// opens. Solid's dev build throws there and the whole explorer is built again;
// other builds keep one more pointermove listener for each opening.
export function FileRowHoverCard(props: FileRowHoverCardProps) {
  const status = () => gitStatusLabel(props.gitStatusCode ?? null);
  const [open, setOpen] = createSignal(false);
  const [row, setRow] = createSignal<HTMLElement | undefined>(undefined, {
    ownedWrite: true,
  });
  let card: HTMLElement | undefined;
  let opening: number | undefined;
  let closing: number | undefined;
  const cancelOpening = () => window.clearTimeout(opening);
  const cancelClosing = () => {
    window.clearTimeout(closing);
    closing = undefined;
  };
  const openLater = () => {
    cancelClosing();
    cancelOpening();
    opening = window.setTimeout(() => setOpen(true), OPEN_DELAY_MS);
  };
  const closeLater = () => {
    closing ??= window.setTimeout(() => {
      closing = undefined;
      setOpen(false);
    }, CLOSE_DELAY_MS);
  };
  const inside = (target: EventTarget | null) =>
    target instanceof Node &&
    !!(row()?.contains(target) || card?.contains(target));
  createEffect(
    () => (open() ? row() : undefined),
    (row) => {
      if (!row) return;
      const move = (event: PointerEvent) => {
        if (
          inside(event.target) ||
          (card &&
            onWayToCard(
              row.getBoundingClientRect(),
              card.getBoundingClientRect(),
              event.clientX,
              event.clientY,
            ))
        )
          cancelClosing();
        else closeLater();
      };
      document.addEventListener("pointermove", move, true);
      return () => document.removeEventListener("pointermove", move, true);
    },
  );
  onCleanup(() => {
    cancelOpening();
    cancelClosing();
  });

  return (
    <Root
      open={open()}
      onOpenChange={setOpen}
      anchorRef={row}
      placement="right-start"
      gutter={8}
      overflowPadding={8}
      forceMount={props.forceMount}
    >
      {props.children({
        ref: setRow,
        onPointerEnter: (event: PointerEvent) => {
          if (event.pointerType !== "touch") openLater();
        },
        onPointerLeave: cancelOpening,
        // Only for the keyboard: a tap also focuses the row.
        onFocus: (event: FocusEvent) => {
          if ((event.currentTarget as HTMLElement).matches(":focus-visible"))
            openLater();
        },
        onBlur: (event: FocusEvent) => {
          cancelOpening();
          // A click on the row moves the focus to the tree; the card stays.
          if (!inside(event.relatedTarget) && !row()?.matches(":hover"))
            closeLater();
        },
        onContextMenu: () => {
          cancelOpening();
          setOpen(false);
        },
      })}
      <Portal>
        <Content
          ref={(element: HTMLElement) => {
            card = element;
          }}
          aria-label={props.name}
          class="z-50 w-72 max-w-[min(18rem,80vw)] origin-(--kb-popper-content-transform-origin) rounded-lg bg-popover p-2.5 text-sm text-popover-foreground shadow-lg ring-1 ring-foreground/5 outline-hidden duration-100 slide-in-from-left-2 dark:ring-foreground/10 data-expanded:animate-in data-expanded:fade-in-0 data-expanded:zoom-in-95 data-closed:animate-out data-closed:fade-out-0 data-closed:zoom-out-95"
          excludedElements={[row]}
          onFocusOutside={(event: Event) => event.preventDefault()}
        >
          <div class="flex min-w-0 flex-col gap-1">
            <span class="truncate text-[13px] font-medium text-popover-foreground">
              {props.name}
            </span>
            <span
              class="truncate font-mono text-[11px] text-muted-foreground"
              title={props.path}
            >
              {truncateMiddle(props.path, 44)}
            </span>
            <div class="flex items-center gap-2 pt-0.5 text-[11px]">
              <Show when={status() && props.gitStatusCode}>
                <span
                  class={`inline-flex items-center gap-1 ${explorerGitTextClass(
                    props.gitStatusCode as GitStatusCode,
                  )}`}
                >
                  <span
                    class="size-1.5 rounded-full bg-current"
                    aria-hidden="true"
                  />
                  {status()}
                </span>
              </Show>
              <Show when={props.gitignored}>
                <span class="text-muted-foreground">Ignored</span>
              </Show>
              <button
                type="button"
                onClick={() => props.onOpenFile(props.path)}
                class="ml-auto shrink-0 rounded-md border border-border px-2 py-0.5 text-[11px] text-popover-foreground hover:bg-accent"
              >
                Open
              </button>
            </div>
          </div>
        </Content>
      </Portal>
    </Root>
  );
}
