import { Button } from "@/ui/button";
import { Dialog } from "@/ui/dialog";
import { Icon } from "@/ui/icon";
import { ArrowExpandDiagonal01Icon } from "@hugeicons/core-free-icons";
import { render } from "@solidjs/web";
import type { Markmap } from "markmap-view";
import { createEffect, createSignal, onCleanup, Show } from "solid-js";
import { ZoomControls } from "@/features/editor/lib/ZoomControls";
import { stepZoom } from "@/features/editor/lib/zoomPan";
import {
  createMermaidCopy,
  MermaidCopyButtons,
} from "./lib/MermaidCopyButtons";
import { mermaidTheme, watchMermaidTheme } from "./loadMermaid";
import { classifyLink } from "./markdownContent";
import { activateLink } from "./lib/markdownLinks";

type Props = {
  code: string;
  path: string;
  openFile?: (path: string, pin?: boolean, fragment?: string) => void;
  inline?: boolean;
};

export function MarkmapPreview(props: Props) {
  let svg!: SVGSVGElement;
  let map: Markmap | undefined;
  let runtime: typeof import("./lib/markmap") | undefined;
  const [theme, setTheme] = createSignal(mermaidTheme());
  const [error, setError] = createSignal("");
  const [ready, setReady] = createSignal(false);
  const [open, setOpen] = createSignal(false);
  const [scale, setScale] = createSignal(1);
  const [fitted, setFitted] = createSignal(true);
  let needsFit = true;
  let observer: ResizeObserver | undefined;
  const controller = new AbortController();
  const copy = createMermaidCopy(
    () => props.code,
    () => (runtime && map && ready() ? runtime.exportMarkmap(map) : null),
    () => (runtime && map && ready() ? runtime.exportMarkmap(map, true) : null),
  );
  onCleanup(watchMermaidTheme(setTheme));
  onCleanup(() => {
    controller.abort();
    observer?.disconnect();
    map?.destroy();
  });
  createEffect(
    () => ({ code: props.code, path: props.path, theme: theme() }),
    ({ code, path }) => {
      let active = true;
      const timer = window.setTimeout(
        async () => {
          try {
            runtime ??= await import("./lib/markmap");
            if (!active) return;
            if (!map) {
              observer = new ResizeObserver(() => {
                if (map && ready() && needsFit && svg.clientWidth && svg.clientHeight) {
                  needsFit = false;
                  void map.fit();
                }
              });
              observer.observe(svg);
              svg.addEventListener("click", followLink, {
                signal: controller.signal,
              });
              svg.addEventListener("auxclick", followLink, {
                signal: controller.signal,
              });
            }
            map ??= runtime.createMarkmap(svg, (value) => {
              setScale(value);
              setFitted(false);
            });
            const first = !map.state.data;
            await runtime.updateMarkmap(map, code, path);
            if (!active) return;
            if (first) setFitted(true);
            needsFit = !svg.clientWidth || !svg.clientHeight;
            setError("");
            setReady(true);
            if (first) requestAnimationFrame(() => {
              if (active && svg.clientWidth && svg.clientHeight) void zoom.fit();
            });
          } catch (reason) {
            if (!active) return;
            setReady(false);
            setError(
              String(reason instanceof Error ? reason.message : reason).split(
                "\n",
              )[0] || "Invalid Markdown",
            );
          }
        },
        map ? 180 : 0,
      );
      return () => {
        active = false;
        window.clearTimeout(timer);
      };
    },
  );

  function followLink(event: MouseEvent) {
    const anchor =
      event.target instanceof Element && event.target.closest("a[href]");
    if (!anchor) return;
    const link = classifyLink(props.path, anchor.getAttribute("href") ?? "");
    if (link)
      activateLink(event, link, {
        signal: controller.signal,
        openFile: props.openFile,
      });
    else event.preventDefault();
  }

  const zoom = {
    scale,
    fitted,
    zoomIn: () => map?.rescale(stepZoom(scale(), 1)),
    zoomOut: () => map?.rescale(stepZoom(scale(), -1)),
    actual: () => map?.rescale(1),
    fit: async () => {
      await map?.fit();
      setFitted(true);
    },
  };
  const fold = async (value: boolean) => {
    if (map && runtime) await runtime.foldMarkmap(map, value);
    setFitted(true);
  };
  const button =
    "rounded-md border border-border bg-popover px-2 py-1 text-xs text-muted-foreground hover:text-foreground";
  return (
    <div
      class={[
        "flex min-w-0 flex-col overflow-hidden bg-background",
        props.inline ? "h-80" : "h-full",
      ]}
    >
      <Show when={ready()}>
        <div class="flex flex-wrap items-center justify-end gap-1 p-1">
          <Show
            when={props.inline}
            fallback={
              <>
                <button
                  type="button"
                  class={button}
                  onClick={() => void fold(false)}
                >
                  Expand all
                </button>
                <button
                  type="button"
                  class={button}
                  onClick={() => void fold(true)}
                >
                  Collapse all
                </button>
                <div class="rounded-md border border-border bg-popover text-xs">
                  <ZoomControls zoom={zoom} />
                </div>
              </>
            }
          >
            <button
              type="button"
              class={`${button} flex items-center gap-1`}
              onClick={() => setOpen(true)}
              aria-label="Expand mind map"
            >
              <Icon icon={ArrowExpandDiagonal01Icon} size={12} /> Expand
            </button>
          </Show>
          <MermaidCopyButtons copy={copy} />
          <Show when={!props.inline}>
            <button
              type="button"
              class={button}
              onClick={copy.downloadPng}
              disabled={copy.busy()}
            >
              Download PNG
            </button>
          </Show>
        </div>
      </Show>
      <Show when={!ready()}>
        <div class="rounded-md border border-border/60 bg-muted/30 p-3 text-xs">
          <Show
            when={error()}
            fallback={<p class="text-muted-foreground">Rendering mind map…</p>}
          >
            <p role="alert" class="text-destructive">
              Mind map could not be rendered: {error()}
            </p>
          </Show>
          <Show when={props.inline}>
            <pre class="overflow-x-auto font-mono text-[11.5px] text-muted-foreground">
              {props.code}
            </pre>
          </Show>
        </div>
      </Show>
      <svg
        ref={svg}
        aria-label="Mind map"
        class="min-h-0 w-full flex-1 touch-none"
        style={{ visibility: ready() ? "visible" : "hidden" }}
      />
      <Show when={open()}>
        <Dialog
          title="Mind map"
          hideHeader
          showCloseButton={false}
          onDismiss={() => setOpen(false)}
          class="flex h-[min(90vh,900px)] w-[min(94vw,1200px)] max-w-none flex-col gap-2 rounded-lg p-3 sm:max-w-none"
        >
          <div class="flex items-center justify-between">
            <span class="font-heading text-xs font-medium">Mind map</span>
            <Button
              type="button"
              size="sm"
              variant="outline"
              onClick={() => setOpen(false)}
            >
              Close
            </Button>
          </div>
          <div class="min-h-0 flex-1">
            <MarkmapPreview
              code={props.code}
              path={props.path}
              openFile={props.openFile}
            />
          </div>
        </Dialog>
      </Show>
    </div>
  );
}

export function mountMarkmapBlock(
  holder: HTMLElement,
  code: string,
  options: Omit<Props, "code"> & { signal: AbortSignal },
) {
  holder.replaceChildren();
  const dispose = render(
    () => (
      <MarkmapPreview
        code={code}
        path={options.path}
        openFile={options.openFile}
        inline
      />
    ),
    holder,
  );
  options.signal.addEventListener("abort", dispose, { once: true });
}
