import "./attachments/markers.css";
import { Button } from "@/ui/button";
import { Icon } from "@/ui/icon";
import { ArrowUp02Icon, StopCircleIcon } from "@hugeicons/core-free-icons";
import { createEffect, Show } from "solid-js";
import type { Intake } from "./attachments/intake";
import { erase, marker, parts } from "./attachments/markers";
import { completion } from "./Completion";
import type { InputContext } from "./commands";
import { composerDrop } from "./pathDrop";

export function messageLayout(width: number, height: number, line: number) {
  return {
    footer: width < 8 * line || height > line,
    height: Math.max(line, Math.min(height, 8 * line)),
  };
}

export function MessageInput(props: {
  inputRef: (el: HTMLTextAreaElement) => void;
  draft: string;
  intake: Intake;
  context: InputContext;
  connected: boolean;
  readonly: boolean;
  edit: (text: string) => void;
  submit: () => void;
  phone: () => boolean;
  label?: string;
  placeholder?: string;
}) {
  let input!: HTMLTextAreaElement;
  const media = props.intake.draft;
  createEffect(() => true, () => media.bind(input, props.edit));
  const count = () => media.items().length;
  let layer: HTMLDivElement | undefined;
  function sync() {
    if (!layer?.isConnected) return;
    layer.scrollTop = input.scrollTop;
    layer.style.visibility =
      layer.scrollHeight === input.scrollHeight &&
      layer.clientWidth === input.clientWidth
        ? ""
        : "hidden";
  }
  function remove(event: Event, back: boolean) {
    if (erase(input, count(), back)) {
      event.preventDefault();
      props.edit(input.value);
    }
  }
  const picker = completion(() => input, props);
  const over = composerDrop(
    () => input,
    () => props.connected && !props.readonly,
    props.edit,
    props.intake.add,
  );
  function fit() {
    if (!input.isConnected) return;
    // Always probe the inline width. Measuring the wider footer layout
    // would make a just-wrapped line toggle back and forth.
    const scroll = input.scrollTop;
    input.parentElement?.removeAttribute("data-footer");
    input.style.height = "auto";
    const line = parseFloat(getComputedStyle(input).lineHeight) || 16;
    const inline = messageLayout(input.clientWidth, input.scrollHeight, line);
    if (inline.footer && input.value)
      input.parentElement?.setAttribute("data-footer", "");
    const size = !input.value
      ? { height: line }
      : inline.footer
        ? messageLayout(input.clientWidth, input.scrollHeight, line)
        : inline;
    input.style.height = `${size.height}px`;
    input.scrollTop = scroll;
    if (count()) queueMicrotask(sync);
  }
  createEffect(() => [props.draft, count()], fit);
  createEffect(
    () => true,
    () => {
      const surface = input.parentElement?.parentElement;
      if (!surface || typeof ResizeObserver === "undefined") return;
      const observer = new ResizeObserver(fit);
      observer.observe(surface);
      for (const child of surface.children) {
        if (child !== input) observer.observe(child);
      }
      return () => observer.disconnect();
    },
  );
  return (
    <>
      <div
        class="message-field"
        onCompositionStart={() =>
          input.parentElement?.setAttribute("data-ime", "")
        }
        onCompositionEnd={() =>
          input.parentElement?.removeAttribute("data-ime")
        }
      >
        <Show when={count() && props.draft.includes("[Image #")}>
          <div ref={layer} aria-hidden="true">
            {parts(props.draft, count()).map((part) =>
              typeof part === "number" ? <mark>{marker(part)}</mark> : part,
            )}
            {props.draft.endsWith("\n") ? "\u200b" : ""}
          </div>
        </Show>
        <textarea
          ref={(el) => {
            input = el;
            props.inputRef(el);
          }}
          aria-label={props.label ?? "Message coordinator"}
          title={
            props.phone()
              ? undefined
              : "Enter to send · Shift+Enter for a new line"
          }
          rows={1}
          class="placeholder:truncate"
          onScroll={sync}
          onBeforeInput={(e) => {
            if (
              !e.isComposing &&
              ["deleteContentBackward", "deleteContentForward"].includes(
                e.inputType,
              )
            )
              remove(e, e.inputType.endsWith("Backward"));
          }}
          placeholder={props.placeholder ?? "Message coordinator…"}
          value={props.draft}
          readonly={props.readonly}
          onPaste={(e) => props.intake.paste(e, e.currentTarget, props.edit)}
          {...picker.attributes}
          onKeyDown={(e) => {
            if (
              !(
                e.isComposing ||
                e.keyCode === 229 ||
                e.ctrlKey ||
                e.metaKey ||
                e.shiftKey ||
                e.altKey
              ) &&
              (e.key === "Backspace" || e.key === "Delete")
            )
              remove(e, e.key === "Backspace");
            picker.attributes.onKeyDown(e);
          }}
        />
      </div>
      <picker.Popup />
      <Show when={over()}>
        <div class="pointer-events-none absolute inset-0 z-10 grid place-items-center rounded-xl border border-primary/45 bg-background text-xs font-medium text-foreground">
          {over() === "image" ? "Drop image here" : "Drop file path here"}
        </div>
      </Show>
    </>
  );
}

export function MessageButton(props: {
  label: string;
  disabled: boolean;
  stop?: boolean;
  run: () => void;
}) {
  return (
    <Button
      size="icon"
      class={
        props.stop || props.disabled
          ? "max-sm:size-11 pointer-coarse:size-11"
          : "max-sm:size-11 pointer-coarse:size-11 bg-koma-accent text-koma-bg hover:bg-koma-accent/90 motion-reduce:transition-none"
      }
      variant={props.stop ? "secondary" : "default"}
      title={props.label}
      disabled={props.disabled}
      onClick={props.run}
    >
      <Icon
        aria-hidden="true"
        icon={props.stop ? StopCircleIcon : ArrowUp02Icon}
        size={16}
        strokeWidth={2}
      />
      <span class="sr-only">{props.label}</span>
    </Button>
  );
}

export function DeliveryNotice(props: {
  stale?: boolean;
  disabled: boolean;
  discard: () => void;
}) {
  return (
    <div class="mx-auto flex w-full max-w-3xl flex-wrap items-center gap-2">
      <p role="alert">
        Delivery uncertain. Check history before retrying.
        {props.stale
          ? " The original context is unavailable. This message cannot be retried."
          : ""}
      </p>
      <Button
        variant="ghost"
        disabled={props.disabled}
        onClick={() => props.discard()}
      >
        Discard draft
      </Button>
    </div>
  );
}
