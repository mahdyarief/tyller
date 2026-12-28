import { Button } from "@/ui/button";
import type { JSX } from "@solidjs/web";
import { createEffect, createSignal, omit, onCleanup, onSettled, Show } from "solid-js";

/** At most three lines, with a button for the rest when there is more. */
export function ClampedText(props: JSX.IntrinsicElements["p"] & { text: string; class?: string }) {
  let box!: HTMLParagraphElement;
  const [open, setOpen] = createSignal(false);
  const [long, setLong] = createSignal(false);
  // An open text is not cut, so only a clamped one can tell.
  const measure = () => {
    if (!open()) setLong(box.scrollHeight > box.clientHeight + 1);
  };
  createEffect(() => props.text, measure);
  let observer: ResizeObserver | undefined;
  onSettled(() => {
    if (typeof ResizeObserver === "undefined") return;
    observer = new ResizeObserver(measure);
    observer.observe(box);
  });
  onCleanup(() => observer?.disconnect());
  return (
    <>
      <p
        {...omit(props, "text", "class")}
        ref={box}
        class={`min-w-0 whitespace-pre-wrap break-words ${open() ? "" : "line-clamp-3"} ${props.class ?? ""}`}
      >
        {/* Blank lines would use up the preview. */}
        {open() ? props.text : props.text.replace(/\n\s*\n/g, "\n")}
      </p>
      <Show when={long()}>
        <Button
          size="xs"
          variant="link"
          class="min-w-0 self-start px-0"
          aria-expanded={open() ? "true" : "false"}
          onClick={() => setOpen(!open())}
        >
          {open() ? "Show less" : "Show more"}
        </Button>
      </Show>
    </>
  );
}
