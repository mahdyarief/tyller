import { Dialog } from "@/ui/dialog";
import { IconButton } from "@/ui/icon-button";
import {
  ArrowExpandDiagonal01Icon,
  Cancel01Icon,
  Download01Icon,
} from "@hugeicons/core-free-icons";
import { render } from "@solidjs/web";
import { createEffect, createSignal, onCleanup, Show } from "solid-js";
import { createMermaidCopy, MermaidCopyButtons } from "./lib/MermaidCopyButtons";
import { mermaidTheme, renderMermaid, watchMermaidTheme } from "./loadMermaid";
import { MermaidCanvas } from "./MermaidCanvas";

/**
 * Renders a ```mermaid fence as a diagram, or as its source if it is invalid.
 * The diagram stays fitted inline; its toolbar and a click open the large
 * viewer with zoom and copy actions.
 */
export function MermaidBlock(props: { code: string }) {
  const [svg, setSvg] = createSignal<string | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  const [open, setOpen] = createSignal(false);
  const copy = createMermaidCopy(() => props.code, svg);
  const [theme, setTheme] = createSignal(mermaidTheme());
  onCleanup(watchMermaidTheme(setTheme));
  createEffect(
    () => ({ code: props.code, theme: theme() }),
    ({ code, theme }) => {
      let active = true;
      void renderMermaid(code, theme).then(
        (result) => {
          if (active) {
            setError(null);
            setSvg(result);
          }
        },
        (reason) => {
          if (active) {
            setSvg(null);
            setError(reason instanceof Error ? reason.message : String(reason));
          }
        },
      );
      return () => {
        active = false;
      };
    },
  );

  return (
    <Show
      when={svg()}
      fallback={
        <div class="rounded-md border border-border/60 bg-muted/30 p-3 text-[12px]">
          <Show
            when={error()}
            fallback={
              <p class="mb-2 text-muted-foreground">Rendering diagram…</p>
            }
          >
            {(message) => (
              <p role="alert" class="mb-2 text-destructive">
                Diagram could not be rendered: {message().split("\n")[0]}
              </p>
            )}
          </Show>
          <pre class="overflow-x-auto font-mono text-[11.5px] text-muted-foreground">
            {props.code}
          </pre>
        </div>
      }
    >
      {(diagram) => (
        <>
          <div>
            <div class="mb-2 flex items-center justify-end gap-1">
              <IconButton label="Expand diagram" icon={ArrowExpandDiagonal01Icon} variant="outline" onClick={() => setOpen(true)} />
              <MermaidCopyButtons copy={copy} />
            </div>
            {/* biome-ignore lint/a11y/useSemanticElements: the diagram is block content, which a button cannot hold. */}
            <div
              class="flex justify-center overflow-x-auto [&_svg]:h-auto [&_svg]:max-w-full"
              onClick={() => setOpen(true)}
              onKeyDown={(event) => {
                if (event.key === "Enter" || event.key === " ") {
                  event.preventDefault();
                  setOpen(true);
                }
              }}
              role="button"
              tabindex={0}
              aria-label="Diagram: open large view"
              title="Open large view"
              innerHTML={diagram()}
            />
          </div>
          <Show when={open()}>
            <Dialog
              title="Diagram"
              hideHeader
              showCloseButton={false}
              onDismiss={() => setOpen(false)}
              class="flex h-[min(90vh,900px)] w-[min(94vw,1200px)] max-w-none flex-col gap-2 rounded-lg p-3 sm:max-w-none"
            >
              <div class="flex items-center justify-between gap-2">
                <span
                  aria-hidden="true"
                  class="font-heading text-xs leading-none font-medium"
                >
                  Diagram
                </span>
                <div class="flex items-center gap-1">
                  <MermaidCopyButtons copy={copy} />
                  <IconButton label="Download diagram as PNG" icon={Download01Icon} disabled={copy.busy()} onClick={() => copy.downloadPng()} />
                  <IconButton label="Close diagram view" icon={Cancel01Icon} onClick={() => setOpen(false)} />
                </div>
              </div>
              <div class="min-h-0 flex-1">
                <MermaidCanvas svg={diagram()} />
              </div>
            </Dialog>
          </Show>
        </>
      )}
    </Show>
  );
}

/** Mounts a diagram into rendered Markdown, which is plain DOM. */
export function mountMermaidBlock(
  holder: HTMLElement,
  code: string,
  signal: AbortSignal,
): void {
  holder.replaceChildren();
  const dispose = render(() => <MermaidBlock code={code} />, holder);
  signal.addEventListener("abort", dispose, { once: true });
}
