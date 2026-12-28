import { Button } from "@/ui/button";
import { FileIcon, FolderIcon } from "@/ui/file-icon";
import { createEffect, For, Show } from "solid-js";
import type { CompletionRow } from "./Completion";

export default function CompletionList(props: {
  id: string;
  rows: CompletionRow[];
  active: number;
  choose: (index: number) => void;
  paths: boolean;
}) {
  let list!: HTMLDivElement;
  createEffect(
    () => props.active,
    (index) => {
      list.children[index]?.scrollIntoView?.({ block: "nearest" });
    },
  );
  return (
    <div
      ref={list}
      role="listbox"
      id={props.id}
      aria-label={props.paths ? "Space paths" : "Chat commands"}
      class="absolute bottom-full left-0 z-20 mb-2 max-h-[min(36dvh,16rem)] w-full max-w-md overflow-y-auto overscroll-contain rounded-xl border border-koma-border bg-popover p-1 text-xs text-koma-fg shadow-lg"
    >
      <For each={props.rows}>
        {(row, index) => (
          <Button
            variant="ghost"
            type="button"
            tabindex={-1}
            id={`${props.id}-${index()}`}
            role="option"
            aria-selected={index() === props.active ? "true" : "false"}
            class="flex w-full justify-start text-left min-h-7 cursor-pointer items-center gap-2 rounded-md px-2 hover:bg-koma-active aria-selected:bg-koma-accent/15 max-sm:min-h-11 pointer-coarse:min-h-11"
            onMouseDown={(event) => event.preventDefault()}
            onClick={() => props.choose(index())}
          >
            <Show
              when={"path" in row ? row : undefined}
              fallback={
                <span class="w-20 shrink-0 font-mono font-medium text-koma-accent">
                  /{row.name}
                </span>
              }
            >
              {(file) =>
                file().is_dir ? (
                  <FolderIcon
                    name={row.name}
                    expanded={false}
                    class="size-4 shrink-0"
                  />
                ) : (
                  <FileIcon name={row.name} class="size-4 shrink-0" />
                )
              }
            </Show>
            <span class="truncate">
              {"path" in row ? row.rel : row.description}
            </span>
          </Button>
        )}
      </For>
    </div>
  );
}

export { searchPaths, insertPath } from "./pathCompletion";
