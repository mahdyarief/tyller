import { isPrimaryModifierPressed } from "@/core/platform";
import { FileIcon, FolderIcon } from "@/ui/file-icon";
import { Icon } from "@/ui/icon";
import { ArrowRight01Icon } from "@hugeicons/core-free-icons";
import { createMemo, Show } from "solid-js";
import { InlineName } from "./InlineName";
import { FileRowHoverCard, GIT_TEXT } from "./FileRowHoverCard";
import { isLoading, type Row } from "./tree";
import type { ExplorerProps } from "./ExplorerTree";
import type { createExplorerState } from "./explorerState";
import type { createExplorerLifecycle } from "./explorerLifecycle";

export function createExplorerRows(props: ExplorerProps, state: ReturnType<typeof createExplorerState>, lifecycle: ReturnType<typeof createExplorerLifecycle>) {
  const { root, explorer, names, isDirectory, expanded, edit, selected, node, shownMeta, rowId, held, focusTree, selectWithModifiers, expand, setEdit, finishEdit } = state;
  const { slow, drag } = lifecycle;

  function renderRow(row: Row) {
    const indentation = { "padding-left": `${6 + row.depth * 12}px` };
    if (row.kind === "status") {
      const error =
        row.path === root()
          ? explorer.openingError() || (row.error ? row.message : "")
          : row.error
            ? row.message
            : "";
      return (
        <div
          class={[
            row.depth ? "h-6 truncate px-2 leading-6" : "px-3 py-2",
            "text-[11px]",
            error ? "text-destructive" : "text-muted-foreground",
          ]}
          style={
            row.depth
              ? { "padding-left": `${24 + row.depth * 12}px` }
              : undefined
          }
        >
          {error ||
            (row.path !== root() || slow() || !isLoading(row)
              ? row.message
              : "")}
        </div>
      );
    }
    const name = () =>
      row.kind === "entry" ? names(row.path) : row.directory ? "" : "untitled";
    // A memo: the same answer from the next tree must not rebuild the row.
    const directory = createMemo(() =>
      row.kind === "entry" ? isDirectory(row.path) : row.directory,
    );
    const open = () => row.kind === "entry" && expanded().has(row.path);
    const editing = () =>
      row.kind === "create" ||
      (edit()?.kind === "rename" && edit()?.path === row.path);
    const chosen = () => selected().has(row.path);
    const decoration = () => {
      const value = node(row.path);
      return shownMeta()?.preferences.gitDecorations &&
        row.kind === "entry" &&
        !row.gitignored &&
        value?.gitStatus
        ? GIT_TEXT[value.gitStatus]
        : "";
    };

    const icon = () => (
      <Show
        when={directory()}
        fallback={<FileIcon name={name()} class="size-4 shrink-0" />}
      >
        <FolderIcon name={name()} expanded={open()} class="size-4 shrink-0" />
      </Show>
    );
    return (
      <Show
        when={editing()}
        fallback={(() => { const buttonContent = (
          <>
            <span class="flex size-3.5 shrink-0 items-center justify-center text-muted-foreground">
              <Show when={directory()}>
                <Icon
                  icon={ArrowRight01Icon}
                  size={12}
                  strokeWidth={2.25}
                  class={["transition-transform", open() && "rotate-90"]}
                />
              </Show>
            </span>
            {icon()}
            <span
              class={["min-w-0 flex-1 truncate", !chosen() && decoration()]}
            >
              {name()}
            </span>
          </>
        ); const renderButton = (triggerProps: any) => (
          <button
            {...triggerProps}
            type="button"
            role="treeitem"
            id={rowId(row.path)}
            aria-level={row.depth + 1}
            aria-selected={chosen() ? "true" : "false"}
            aria-expanded={
              directory() ? (open() ? "true" : "false") : undefined
            }
            tabindex={-1}
            data-fs-path={row.path}
            onClick={(event) => {
              if (held() || drag.suppressClick() || edit()) return;
              focusTree();
              selectWithModifiers(row.path, event);
              if (event.shiftKey || isPrimaryModifierPressed(event)) return;
              if (directory()) expand(row.path, !open());
              else props.onOpenFile(row.path);
            }}
            onDblClick={() => {
              if (!held() && !directory() && selected().size === 1)
                setEdit({ path: row.path, kind: "rename" });
            }}
            class={[
              "group flex h-6 w-full min-w-0 cursor-pointer items-center gap-1.5 px-1.5 text-left text-xs transition-colors hover:bg-koma-hover",
              chosen()
                ? "bg-koma-active text-foreground"
                : shownMeta()?.preferences.gitDecorations &&
                    row.kind === "entry" &&
                    row.gitignored
                  ? "text-muted-foreground/70"
                  : "text-foreground/85",
              drag.destination() === row.path &&
                "bg-primary/10 ring-1 ring-inset ring-primary/60",
            ]}
            style={indentation}
          >
            {buttonContent}
          </button>
        ); return directory() || row.kind !== "entry" ? renderButton({}) : (
          <FileRowHoverCard
            path={row.path}
            name={name()}
            gitStatusCode={node(row.path)?.gitStatus ?? null}
            gitignored={row.gitignored}
            onOpenFile={props.onOpenFile}
          >
            {renderButton}
          </FileRowHoverCard>
        ); })()}
      >
        <div
          class="flex h-6 w-full min-w-0 items-center gap-1.5 px-1.5 text-xs"
          style={indentation}
        >
          <span class="size-3.5 shrink-0" />
          {icon()}
          <InlineName
            initial={row.kind === "entry" ? name() : ""}
            placeholder={
              row.kind === "create"
                ? row.directory
                  ? "New folder"
                  : "New file"
                : undefined
            }
            onCommit={finishEdit}
            onCancel={() => finishEdit()}
          />
        </div>
      </Show>
    );
  }
  return {
    renderRow,
  };
}
