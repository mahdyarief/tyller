import { useZoomPan } from "@/features/editor/lib/useZoomPan";
import { ZoomControls } from "@/features/editor/lib/ZoomControls";
import { svgNaturalSize } from "@/features/editor/lib/zoomPan";
import { createMemo, type Element, Show } from "solid-js";

const INSET = { width: 48, height: 72 };

export function MermaidCanvas(props: {
  svg: string;
  resetKey?: unknown;
  topSlot?: Element;
  children?: Element;
}) {
  const natural = createMemo(() => svgNaturalSize(props.svg));
  const key = () =>
    props.resetKey ??
    (natural() ? `${natural()!.width}x${natural()!.height}` : "svg");
  const zoom = useZoomPan(natural, key, INSET);

  return (
    <div class="relative h-full min-h-0">
      <div
        ref={zoom.setViewport}
        class="tyller-visible-scrollbar h-full min-h-0 overflow-auto bg-background"
        style={{ "touch-action": "pan-x pan-y" }}
        onDblClick={(event) =>
          zoom.toggle({ x: event.clientX, y: event.clientY })
        }
      >
        {props.topSlot}
        <div class="flex min-h-full w-max min-w-full items-center justify-center p-6 pt-12">
          <div
            ref={zoom.setContent}
            class={
              natural()
                ? "shrink-0 [&_svg]:size-full! [&_svg]:max-w-none!"
                : "[&_svg]:h-auto [&_svg]:max-w-full"
            }
            style={
              zoom.size()
                ? {
                    width: `${zoom.size()!.width}px`,
                    height: `${zoom.size()!.height}px`,
                  }
                : undefined
            }
            innerHTML={props.svg}
          />
        </div>
      </div>
      <Show when={natural()}>
        <div class="absolute right-3 bottom-3 z-10 flex items-center gap-1">
          {props.children}
          <div class="rounded-md border border-border bg-popover text-xs shadow-sm">
            <ZoomControls zoom={zoom} />
          </div>
        </div>
      </Show>
    </div>
  );
}
