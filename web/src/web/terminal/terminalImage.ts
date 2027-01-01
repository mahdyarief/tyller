import type { OrderedInput } from "@/core/OrderedInput";
import { shellDialect } from "@/core/shellQuote";
import { ghosttyBlocks } from "@/features/terminal/ghostty/blockSessionRegistry";
import {
  deviceClipboard,
  devicePng,
} from "@/features/terminal/lib/deviceImage";
import { imageArgument } from "@/features/terminal/lib/pasteImage";
import { toast } from "@/ui/toast";
import { createEffect, onCleanup } from "solid-js";
import { uploadTerminalImage } from "../api";
import { encodePaste } from "./input";
import type { PaneState } from "./paneState";

export async function terminalImage(
  file: Blob,
  ptyId: number,
  documentNonce: string,
  session: string,
  current: () => boolean,
) {
  try {
    const png = await devicePng(file);
    if (!current()) return null;
    const result = await uploadTerminalImage(
      ptyId,
      png,
      documentNonce,
      session,
    );
    if (!current()) return null;
    const dialect =
      shellDialect(result.shell) ??
      (result.path.startsWith("/") ? "posix" : "powershell");
    const text = imageArgument(result.path, dialect);
    if (!text) throw Error("Invalid image path.");
    return text;
  } catch (error) {
    if (current())
      toast.error("Could not paste image", { description: String(error) });
  }
  return null;
}

export function createDevicePaste(
  pane: PaneState,
  sendBytes: (bytes: Uint8Array, paste: boolean) => boolean,
  queue: OrderedInput,
) {
  const { props, refs } = pane;
  let revision = 0;
  const reset = () => {
    revision++;
    queue.cancel();
  };
  const outside = (event: FocusEvent) => {
    const area = refs.input?.closest("[data-terminal-input-area]");
    if (area && !area.contains(event.target as Node)) reset();
  };
  document.addEventListener("focusin", outside, true);
  window.addEventListener("blur", reset);
  onCleanup(() => {
    reset();
    document.removeEventListener("focusin", outside, true);
    window.removeEventListener("blur", reset);
  });
  createEffect(
    () => [
      props.focused,
      props.hidden,
      props.ptyId,
      props.typing,
      props.session,
      props.documentNonce,
      pane.restarts(),
      pane.control() === "other",
    ],
    reset,
  );

  return (file?: Blob) => {
    const { ptyId, session, documentNonce, app } = props;
    const model = refs.modelRef;
    const start = revision;
    const blocks = () =>
      props.leafId == null ? undefined : ghosttyBlocks(props.leafId);
    const prompt = () =>
      blocks()?.getMode() === "prompt" ? blocks()?.paste : null;
    const editor = prompt();
    const current = () =>
      start === revision &&
      prompt() === editor &&
      model === refs.modelRef &&
      props.ptyId === ptyId &&
      props.session === session &&
      props.documentNonce === documentNonce &&
      props.typing === true &&
      props.focused !== false &&
      !props.hidden &&
      !refs.hidden &&
      !refs.ended;
    if (!model || !current()) return;
    const read = async () => {
      let content: string | Blob;
      try {
        content = file ?? (await deviceClipboard());
      } catch {
        toast.info("Use the keyboard or a long press to paste");
        return null;
      }
      if (!current()) return null;
      if (typeof content === "string") {
        if (!content) toast.info("Nothing to paste");
        return content || null;
      }
      if (!app || !session || !documentNonce) {
        toast.error("Open the app to paste images.");
        return null;
      }
      return terminalImage(content, ptyId, documentNonce, session, current);
    };
    if (editor) {
      editor(read());
      return;
    }
    queue.read(read, text => current() && sendBytes(encodePaste(model, text), true));
  };
}
