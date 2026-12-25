import { createSignal, Show } from "solid-js";
import { useZoomPan } from "./lib/useZoomPan";
import { ZoomControls } from "./lib/ZoomControls";
import { type Size, svgNaturalSize } from "./lib/zoomPan";

type Props = {
  src: string;
  name: string;
  sizeLabel?: string;
  reserveToggleSpace?: boolean;
};

export function ImagePreview(props: Props) {
  const [grid, setGrid] = createSignal(true);
  const [loaded, setLoaded] = createSignal<{
    src: string;
    width: number;
    height: number;
  } | null>(null);

  const dims = () => (loaded()?.src === props.src ? loaded() : null);

  const natural = (): Size | null => {
    const d = dims();
    if (d && (d.width > 0 || d.height > 0)) {
      return { width: d.width || 300, height: d.height || 150 };
    }
    // SVG with no size of its own
    const svgSize = svgNaturalSize(
      props.src.startsWith("data:image/svg")
        ? decodeURIComponent(props.src.split(",")[1] ?? "")
        : "",
    );
    if (svgSize) return svgSize;
    return null;
  };

  const zoom = useZoomPan(natural, () => props.name, { width: 32, height: 32 });

  const [failed, setFailed] = createSignal<string | null>(null);
  const isFailed = () => failed() === props.src;

  const meta = () => {
    const d = dims();
    const parts: string[] = [];
    if (d && d.width > 0) parts.push(`${d.width} × ${d.height} px`);
    if (props.sizeLabel) parts.push(props.sizeLabel);
    return parts;
  };

  return (
    <div class="flex h-full min-h-0 w-full flex-col bg-background">
      <div
        class={`flex shrink-0 items-center justify-between gap-3 border-b border-border py-1.5 pl-3 text-xs text-muted-foreground ${
          props.reserveToggleSpace ? "min-h-12 pr-44" : "pr-3"
        }`}
      >
        <span class="min-w-0 truncate" title={props.name}>
          {meta().length > 0 ? meta().join(" · ") : props.name}
        </span>
        <div class="flex shrink-0 items-center gap-1">
          <ZoomControls zoom={zoom} />
          <span class="mx-1 h-4 w-px bg-border" aria-hidden="true" />
          <button
            type="button"
            onClick={() => setGrid((v) => !v)}
            aria-pressed={grid() ? "true" : "false"}
            class={`rounded-md px-2 py-0.5 ${grid() ? "bg-accent text-foreground" : "text-muted-foreground hover:text-foreground"}`}
            title="Show a grid behind transparent areas"
          >
            Grid
          </button>
        </div>
      </div>
      <div
        ref={(el) => zoom.setViewport(el)}
        class="min-h-0 flex-1 overflow-auto"
        style={{ "touch-action": "pan-x pan-y" }}
        onDblClick={(e) => zoom.toggle({ x: e.clientX, y: e.clientY })}
      >
        <div class="flex min-h-full w-max min-w-full items-center justify-center p-4">
          <Show when={isFailed()}>
            <p role="alert" class="text-xs text-muted-foreground">
              This image could not be displayed.
            </p>
          </Show>
          <Show when={!isFailed()}>
            <div
              ref={(el) => zoom.setContent(el)}
              class="shrink-0"
              style={
                zoom.size()
                  ? {
                      width: `${zoom.size()!.width}px`,
                      height: `${zoom.size()!.height}px`,
                    }
                  : { visibility: "hidden" }
              }
            >
              <img
                src={props.src}
                decoding="async"
                draggable={false}
                alt={props.name}
                onLoad={(e) => {
                  const t = e.currentTarget;
                  setLoaded({
                    src: props.src,
                    width: t.naturalWidth,
                    height: t.naturalHeight,
                  });
                }}
                onError={() => setFailed(props.src)}
                class={`max-w-none rounded-md border border-border shadow-sm ${zoom.size() ? "size-full" : ""}`}
                style={
                  grid()
                    ? {
                        "background-image":
                          "conic-gradient(var(--muted) 0.25turn, transparent 0.25turn 0.5turn, var(--muted) 0.5turn 0.75turn, transparent 0.75turn)",
                        "background-size": "20px 20px",
                      }
                    : undefined
                }
              />
            </div>
          </Show>
        </div>
      </div>
    </div>
  );
}
