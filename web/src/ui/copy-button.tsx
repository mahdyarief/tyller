import { writeClipboardText } from "@/core/textClipboard";
import { Button } from "@/ui/button";
import { IconButton } from "@/ui/icon-button";
import { toast } from "@/ui/toast";
import { Copy01Icon, Tick02Icon } from "@hugeicons/core-free-icons";
import { createSignal, onCleanup, Show } from "solid-js";

/** Copies a text. An icon, unless a label has to say what is copied. */
export function CopyButton(props: {
  text: string;
  label?: string;
  /** Completes the name of the icon where several stand together. */
  of?: string;
  /** Stands in a sentence for a text that is too long to read. */
  short?: string;
  size?: "sm" | "default";
}) {
  const [copied, setCopied] = createSignal(false);
  let timer: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(timer));
  const copy = () =>
    void writeClipboardText(props.text).then(
      () => {
        setCopied(true);
        clearTimeout(timer);
        timer = setTimeout(() => setCopied(false), 1500);
      },
      (e) => toast.error("Couldn't copy", { description: String(e) }),
    );
  return (
    <Show
      when={props.label}
      fallback={
        <Show
          when={props.short}
          fallback={
        <IconButton
          label={[copied() ? "Copied" : "Copy", props.of].filter(Boolean).join(" ")}
          icon={copied() ? Tick02Icon : Copy01Icon}
          onClick={copy}
        />
          }
        >
          <Button
            variant="ghost"
            size="xs"
            class="inline h-auto min-h-0! rounded-sm px-0 align-baseline font-mono text-[0.95em] font-normal underline decoration-dotted underline-offset-2"
            aria-label={`${copied() ? "Copied" : "Copy"} ${props.text}`}
            title={props.text}
            onClick={copy}
          >
            {copied() ? "Copied" : props.short}
          </Button>
        </Show>
      }
    >
      <Button type="button" variant="outline" size={props.size ?? "sm"} onClick={copy}>
        {copied() ? "Copied" : props.label}
      </Button>
    </Show>
  );
}
