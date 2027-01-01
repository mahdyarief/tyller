import { parseOsc52Clipboard } from "@/core/oscClipboard";
import { writeClipboardText } from "@/core/textClipboard";
import { toast } from "@/ui/toast";

/** An input grant never authorizes unattended device clipboard changes. */
export function clipboardOffer(current: () => boolean) {
  const offer = (text: string) => {
    if (!text || !current()) return;
    toast.info("Terminal wants to copy text to this device", {
      id: "terminal-clipboard-offer",
      duration: 8000,
      action: {
        label: "Copy",
        onClick(event) {
          if (!event.isTrusted || !current()) return;
          void writeClipboardText(text, { isCurrent: current }).catch(() =>
            toast.error("Could not copy terminal text"),
          );
        },
      },
    });
  };
  return {
    offer,
    osc52(selection: string, data: string) {
      if (!current()) return;
      const value = parseOsc52Clipboard(`${selection};${data}`);
      if (value) offer(value);
    },
  };
}
