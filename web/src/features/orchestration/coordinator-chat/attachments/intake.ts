import { isTauri } from "@tauri-apps/api/core";
import { blockFileNavigation } from "../pathDrop";
import type { ImageDraft } from "./draft";

export function intake(
  draft: ImageDraft,
  remote: boolean,
  generation: () => number,
  enabled: () => boolean,
) {
  function add(files: File[] | string[]) {
    if (enabled()) draft.add(files, generation());
  }
  return {
    draft,
    add,
    drop(event: DragEvent) {
      blockFileNavigation(event);
      if (
        !enabled() ||
        (!remote &&
          !(event.target as Element)?.closest?.("[data-image-picker]"))
      )
        return;
      const files = Array.from(event.dataTransfer?.files ?? []);
      if (files.length) draft.add(files, generation(), true);
    },
    paste(
      event: ClipboardEvent,
      input: HTMLTextAreaElement,
      edit: (text: string) => void,
    ) {
      if (!enabled()) return;
      const data = event.clipboardData;
      const text = data?.getData("text/plain") ?? "";
      const images = Array.from(data?.files ?? []).filter((file) =>
        file.type.startsWith("image/"),
      );
      const files = images.filter((file) => file.size);
      const items = Array.from(data?.items ?? []).filter((item) =>
        item.type.startsWith("image/"),
      );
      if (!files.length)
        for (const item of items) {
          const file = item.getAsFile();
          if (file?.size) files.push(file);
        }
      if (
        !files.length &&
        (remote ||
          !isTauri() ||
          (!images.length &&
            !items.length &&
            (text || data?.types?.includes("text/plain"))))
      )
        return;
      event.preventDefault();
      if (text) {
        input.setRangeText(
          text,
          input.selectionStart,
          input.selectionEnd,
          "end",
        );
        edit(input.value);
      }
      if (files.length) add(files);
      else draft.add([undefined], generation());
    },
  };
}
export type Intake = ReturnType<typeof intake>;
