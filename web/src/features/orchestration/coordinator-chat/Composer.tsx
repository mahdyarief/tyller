import type { Intake } from "./attachments/intake";
import { composerDrop } from "./pathDrop";
import { Button } from "@/ui/button";
import { Icon } from "@/ui/icon";
import { ArrowUp02Icon, StopIcon } from "@hugeicons/core-free-icons";
import { createEffect, Show } from "solid-js";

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
  connected: boolean;
  readonly: boolean;
  edit: (text: string) => void;
  submit: () => void;
  phone: () => boolean;
}) {
  let input!: HTMLTextAreaElement;
  const over = composerDrop(() => input, () => props.connected && !props.readonly, props.edit, props.intake.add);
  function fit() {
    if (!input.isConnected) return;
    // Always probe the inline width. Measuring the wider footer layout
    // would make a just-wrapped line toggle back and forth.
    const scroll = input.scrollTop;
    input.removeAttribute("data-footer");
    input.style.height = "auto";
    const line = parseFloat(getComputedStyle(input).lineHeight) || 16;
    const inline = messageLayout(input.clientWidth, input.scrollHeight, line);
    if (inline.footer && input.value) input.setAttribute("data-footer", "");
    const size = !input.value ? {height: line} : inline.footer ? messageLayout(input.clientWidth, input.scrollHeight, line) : inline;
    input.style.height = `${size.height}px`;
    input.scrollTop = scroll;
  }
  createEffect(() => props.draft, fit);
  createEffect(() => true, () => {
    const surface = input.parentElement;
    if (!surface || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(fit);
    observer.observe(surface);
    for (const child of surface.children) {
      if (child !== input) observer.observe(child);
    }
    return () => observer.disconnect();
  });
  return (
    <>
    <textarea
      ref={(el) => { input = el; props.inputRef(el); }}
      aria-label="Message coordinator"
      title={props.phone() ? undefined : "Enter to send · Shift+Enter for a new line"}
      rows={1}
      class="order-2 w-full min-w-0 resize-none overflow-y-auto bg-transparent px-1.5 text-xs leading-4 outline-none placeholder:truncate data-footer:order-first data-footer:col-span-full data-footer:my-1"
      placeholder="Message coordinator…"
      value={props.draft}
      readonly={props.readonly}
      onPaste={e => props.intake.paste(e, e.currentTarget, props.edit)}
      onInput={(e) => props.edit(e.currentTarget.value)}
      onKeyDown={(e) => {
        if (e.key !== "Enter" || e.shiftKey || e.isComposing || e.keyCode === 229 || props.phone()) return;
        e.preventDefault();
        if (!e.repeat) props.submit();
      }}
    />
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
      class={props.stop || props.disabled ? "max-sm:size-11 pointer-coarse:size-11" : "max-sm:size-11 pointer-coarse:size-11 bg-koma-accent text-koma-bg hover:bg-koma-accent/90 motion-reduce:transition-none"}
      variant={props.stop ? "secondary" : "default"}
      title={props.label}
      disabled={props.disabled}
      onClick={props.run}
    >
      <Icon aria-hidden="true" icon={props.stop ? StopIcon : ArrowUp02Icon} size={16} strokeWidth={2} />
      <span class="sr-only">{props.label}</span>
    </Button>
  );
}

export function DeliveryNotice(props: { stale?: boolean; disabled: boolean; discard: () => void }) {
  return (
    <>
      <p role="alert">
        Delivery uncertain. Check history before retrying.
        {props.stale ? " The engine changed. This message cannot be retried." : ""}
      </p>
      <Button variant="ghost" disabled={props.disabled} onClick={() => props.discard()}>
        Discard draft
      </Button>
    </>
  );
}
