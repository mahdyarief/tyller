import { createEffect, createSignal, onCleanup, Show } from "solid-js";
import { createMermaidCopy, MermaidCopyButtons } from "./lib/MermaidCopyButtons";
import {
  applyMermaidResult,
  initialMermaidPreview,
  type MermaidRenderResult,
} from "./lib/mermaidPreview";
import { mermaidTheme, renderMermaid, watchMermaidTheme } from "./loadMermaid";
import { MermaidCanvas } from "./MermaidCanvas";

const ERROR_BAR =
  "border-b border-destructive/30 bg-[color-mix(in_srgb,var(--destructive)_10%,var(--background))] px-4 py-1.5 text-[11.5px] text-destructive";

/**
 * Renders a whole `.mmd` / `.mermaid` file as one diagram, from the live
 * editor buffer, and redraws it when the app's theme changes.
 */
export function MermaidPreview(props: { code: string }) {
  const [theme, setTheme] = createSignal(mermaidTheme());
  onCleanup(watchMermaidTheme(setTheme));

  const [state, setState] = createSignal(initialMermaidPreview);
  const copy = createMermaidCopy(
    () => props.code,
    () => state().svg,
  );

  createEffect(
    () => ({ code: props.code, theme: theme() }),
    ({ code, theme }) => {
      let alive = true;
      void (async () => {
        let result: MermaidRenderResult;
        try {
          result = code.trim()
            ? { kind: "ok", svg: await renderMermaid(code, theme) }
            : { kind: "empty" };
        } catch (error) {
          result = {
            kind: "error",
            message: error instanceof Error ? error.message : String(error),
          };
        }
        if (alive) setState((prev) => applyMermaidResult(prev, result));
      })();
      return () => {
        alive = false;
      };
    },
  );

  return (
    <Show
      when={state().svg}
      fallback={
        <div class="relative h-full min-h-0 bg-background">
          <Show
            when={state().error}
            fallback={
              <p class="p-6 pt-12 text-center text-xs text-muted-foreground">
                {state().loading ? "Rendering diagram…" : "Empty diagram"}
              </p>
            }
          >
            <div role="alert" class={ERROR_BAR}>
              Diagram could not be rendered: {state().error}
            </div>
          </Show>
        </div>
      }
    >
      {(svg) => (
        <MermaidCanvas
          svg={svg()}
          topSlot={
            <Show when={state().error}>
              <div
                role="alert"
                class={`sticky top-0 left-0 z-10 pe-40 ${ERROR_BAR}`}
              >
                Diagram could not be rendered: {state().error}
                <span class="text-muted-foreground">
                  {" "}
                  · showing the last version that rendered
                </span>
              </div>
            </Show>
          }
        >
          <MermaidCopyButtons copy={copy} />
        </MermaidCanvas>
      )}
    </Show>
  );
}
