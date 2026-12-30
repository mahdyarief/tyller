import { Button } from "@/ui/button";
import type { JSX } from "@solidjs/web";
import { createEffect, createSignal, omit, onSettled, Show } from "solid-js";

/** Measure after rendering a preview. Expanded text has no clamp to measure. */
export function createClampedOverflow(
  element: () => HTMLElement | undefined,
  expanded: () => boolean,
  content: () => unknown,
  overflows: (element: HTMLElement) => boolean,
) {
  const [cut, setCut] = createSignal(false);
  const measure = () => {
    const box = element();
    if (box) setCut(overflows(box));
  };
  createEffect(
    () => (expanded() ? undefined : content()),
    (preview) => {
      if (preview !== undefined) measure();
    },
  );
  onSettled(() => {
    const box = element();
    if (!box || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() => {
      if (!expanded()) measure();
    });
    observer.observe(box);
    return () => observer.disconnect();
  });
  return cut;
}

/** At most three lines, with a button for the rest when there is more. */
export function ClampedText(
  props: JSX.IntrinsicElements["p"] & { text: string; class?: string },
) {
  let box!: HTMLParagraphElement;
  const [open, setOpen] = createSignal(false);
  const long = createClampedOverflow(
    () => box,
    open,
    () => props.text,
    (el) => el.scrollHeight > el.clientHeight + 1,
  );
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
