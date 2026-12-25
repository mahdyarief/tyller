import { writeClipboardText } from "@/core/textClipboard";
import { Button } from "@/ui/button";
import { toast } from "@/ui/toast";
import { createSignal, onCleanup } from "solid-js";

/** Copies an error or a log, so it can be pasted into a report as is. */
export function CopyButton(props: {
  text: string;
  label?: string;
  size?: "sm" | "default";
}) {
  const [copied, setCopied] = createSignal(false);
  let timer: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(timer));
  return (
    <Button
      type="button"
      variant="outline"
      size={props.size ?? "sm"}
      onClick={() =>
        void writeClipboardText(props.text).then(
          () => {
            setCopied(true);
            clearTimeout(timer);
            timer = setTimeout(() => setCopied(false), 1500);
          },
          (e) => toast.error("Couldn't copy", { description: String(e) }),
        )
      }
    >
      {copied() ? "Copied" : (props.label ?? "Copy")}
    </Button>
  );
}
