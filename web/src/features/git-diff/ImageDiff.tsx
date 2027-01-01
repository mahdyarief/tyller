import type { ImageSides } from "@/core/bindings";
import { For, Show } from "solid-js";

/** The old and the new picture of a changed image file. */
export function ImageDiff(props: { images: ImageSides; path: string }) {
  const sides = () =>
    [
      { label: "Before", src: props.images.before },
      { label: "After", src: props.images.after },
    ].filter((side) => side.src);
  return (
    <div class="flex flex-wrap items-start justify-center gap-4 p-4">
      <For each={sides()}>
        {(side) => (
          <figure class="flex min-w-0 max-w-full flex-1 basis-56 flex-col items-center gap-2">
            <figcaption class="text-xs text-muted-foreground">
              {side.label}
            </figcaption>
            <img
              src={side.src ?? undefined}
              alt={`${side.label}: ${props.path}`}
              class="max-h-[60vh] max-w-full rounded-md border border-border object-contain"
            />
          </figure>
        )}
      </For>
      <Show when={props.images.tooLarge}>
        <p class="w-full text-center text-xs text-muted-foreground">
          An image over 2 MB is not shown.
        </p>
      </Show>
    </div>
  );
}
