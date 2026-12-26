import type { SearchHit } from "@/core/commands";
import { parentDir } from "@/core/pathParent";
import { isWithinRoot } from "@/features/explorer/lib/cwdFollow";
import { Button } from "@/ui/button";
import { FolderIcon } from "@/ui/file-icon";
import { Icon } from "@/ui/icon";
import { MenuActions } from "@/ui/menu-items";
import { MenuPopup } from "@/ui/menu-popup";
import { VirtualList } from "@/ui/virtual-list/virtual-list";
import { ArrowUp01Icon, FileAddIcon, Folder01Icon, FolderAddIcon, Refresh01Icon, Search01Icon } from "@hugeicons/core-free-icons";
import { Show } from "solid-js";
import { ExplorerSearch } from "./ExplorerSearch";
import { rootName, rowKey } from "./tree";
import { ROW_HEIGHT } from "./explorerScope";
import type { Props, Scope } from "./explorerScope";
import { createExplorerState } from "./explorerState";
import { createExplorerOperations } from "./explorerOperations";
import { createExplorerLifecycle } from "./explorerLifecycle";
import { createExplorerMenu } from "./explorerMenu";
import { createExplorerRows } from "./ExplorerRows";

export type ExplorerProps = Props & {
  scope: Scope;
  /** On screen; false while its rows load behind the previous folder. */
  front: boolean;
  search: boolean;
  setSearch(open: boolean): void;
  query: string;
  setQuery(query: string): void;
  onReady(): void;
  onFail(): void;
  takeFocus(): boolean;
  spaceRootToggle?: { up: boolean; toggle(): void };
};

export function Explorer(props: ExplorerProps) {
  const state: ReturnType<typeof createExplorerState> = createExplorerState(props);
  const { explorer, reportError, isDirectory, workspace, enabled, query, windows, root, setContextOpen, tree, anchor, search, held, closeSearch, setSearch, rowId, setContext, beginCreate, refresh, contextOpen, setQuery, editKey, context } = state;
  const operations: ReturnType<typeof createExplorerOperations> = createExplorerOperations(props, state);
  const lifecycle: ReturnType<typeof createExplorerLifecycle> = createExplorerLifecycle(props, state, operations);
  const { drag } = lifecycle;
  const menu: ReturnType<typeof createExplorerMenu> = createExplorerMenu(props, state, operations);
  const { openContext, keyDown, onContextMenu, menuActions } = menu;
  const rows: ReturnType<typeof createExplorerRows> = createExplorerRows(props, state, lifecycle);
  const { renderRow } = rows;

  return (
    <div ref={state.container} class="flex h-full flex-col outline-none">
      <div class="hit-dense [--hit-height:36px] flex h-9 shrink-0 items-center gap-0.5 border-b border-koma-border bg-koma-panel px-1.5">
        <span
          class="@container flex min-w-0 flex-1 items-center text-[11px] font-medium text-koma-dim"
          title={root()}
        >
          <FolderIcon
            name={rootName(root(), windows)}
            height={15}
            width={15}
            class="mx-1.5 hidden shrink-0 @min-[90px]:block"
          />
          <span class="truncate">{rootName(root(), windows)}</span>
        </span>
        <input
          ref={(el) => { menu.uploadInput = el; }}
          type="file"
          multiple
          class="hidden"
          tabindex={-1}
          onChange={async (event) => {
            const files = [...(event.currentTarget.files ?? [])];
            event.currentTarget.value = "";
            const dest = menu.uploadInput?.dataset.dest;
            const transfer = props.transfer;
            if (!files.length || !dest || !transfer) return;
            if (!isWithinRoot(dest, root())) { reportError("Upload destination is outside the explorer root"); return; }
            try {
              const result = await transfer.upload(files, dest);
              if (!explorer.isCurrent(explorer.id() ?? "")) return;
              if (result.failed.length) reportError(`Upload failed for ${result.failed.length} file(s): ${result.failed.join(", ")}`);
              refresh();
            } catch (e) {
              if ((e as { name?: string })?.name === "AbortError") return;
              reportError(e);
            }
          }}
        />
        <input
          ref={(el) => {
            menu.folderInput = el;
            el?.setAttribute("webkitdirectory", "");
          }}
          type="file"
          class="hidden"
          tabindex={-1}
          onChange={async (event) => {
            const files = [...(event.currentTarget.files ?? [])];
            event.currentTarget.value = "";
            const dest = menu.folderInput?.dataset.dest;
            const transfer = props.transfer;
            if (!files.length || !dest || !transfer) return;
            if (!isWithinRoot(dest, root())) { reportError("Upload destination is outside the explorer root"); return; }
            try {
              const result = await transfer.upload(files, dest);
              if (!explorer.isCurrent(explorer.id() ?? "")) return;
              if (result.failed.length) reportError(`Upload failed for ${result.failed.length} file(s): ${result.failed.join(", ")}`);
              refresh();
            } catch (e) {
              if ((e as { name?: string })?.name === "AbortError") return;
              reportError(e);
            }
          }}
        />
        <Show when={props.spaceRootToggle}>
          {(toggle) => {
            const label = () =>
              toggle().up ? "Go to Space folder" : "Go to terminal folder";
            return (
              <Button
                variant="ghost"
                size="icon"
                class="size-6 text-muted-foreground hover:text-foreground"
                title={label()}
                aria-label={label()}
                onClick={() => toggle().toggle()}
              >
                <Icon
                  icon={ArrowUp01Icon}
                  size={13}
                  strokeWidth={2}
                  class={[!toggle().up && "rotate-180"]}
                />
              </Button>
            );
          }}
        </Show>
        <Show when={props.onPickFolder}>
          <Button
            variant="ghost"
            size="icon"
            class="size-6 text-muted-foreground hover:text-foreground"
            title="Open folder"
            aria-label="Open folder"
            onClick={() => props.onPickFolder?.()}
          >
            <Icon icon={Folder01Icon} size={13} strokeWidth={2} />
          </Button>
        </Show>
        <Button
          variant="ghost"
          size="icon"
          class="size-6 text-muted-foreground hover:text-foreground"
          title="Search files"
          aria-label="Search files"
          onClick={() => {
            if (search()) closeSearch();
            else setSearch(true);
          }}
        >
          <Icon icon={Search01Icon} size={13} strokeWidth={2} />
        </Button>
        <Button
          variant="ghost"
          size="icon"
          class="size-6 text-muted-foreground hover:text-foreground"
          title="New file"
          aria-label="New file"
          disabled={!enabled()}
          onClick={() => beginCreate(root(), false)}
        >
          <Icon icon={FileAddIcon} size={13} strokeWidth={2} />
        </Button>
        <Button
          variant="ghost"
          size="icon"
          class="size-6 text-muted-foreground hover:text-foreground"
          title="New folder"
          aria-label="New folder"
          disabled={!enabled()}
          onClick={() => beginCreate(root(), true)}
        >
          <Icon icon={FolderAddIcon} size={13} strokeWidth={2} />
        </Button>
        <Button
          variant="ghost"
          size="icon"
          class="size-6 text-muted-foreground hover:text-foreground"
          title="Refresh"
          aria-label="Refresh"
          onClick={refresh}
        >
          <Icon icon={Refresh01Icon} size={12} strokeWidth={2} />
        </Button>
      </div>
      <Show when={props.front && search()}>
        <ExplorerSearch
          autofocus={!state.searchCarried}
          root={root()}
          workspace={workspace}
          query={query()}
          setQuery={setQuery}
          enabled={enabled()}
          showHidden={props.preferences.showHidden}
          onClose={closeSearch}
          onOpenFile={(path) => props.onOpenFile(path)}
          onMenu={(event, hit: SearchHit) =>
            openContext(event, { path: hit.path, directory: hit.is_dir }, true)
          }
        />
      </Show>
      <VirtualList
        items={tree().rows}
        getKey={rowKey}
        rowHeight={ROW_HEIGHT}
        onScroll={(event) => {
          if (state.settled)
            state.topRow = Math.round(event.currentTarget.scrollTop / ROW_HEIGHT);
        }}
        overscan={8}
        keepMountedKey={editKey()}
        role="tree"
        inert={!!held()}
        tabindex={0}
        onKeyDown={keyDown}
        aria-label="Files"
        aria-multiselectable="true"
        aria-activedescendant={anchor() ? rowId(anchor() ?? "") : undefined}
        data-explorer-drop=""
        class={[
          "tyller-visible-scrollbar min-h-0 min-w-0 flex-1 overflow-x-hidden [scrollbar-gutter:stable]",
          search() && query().trim() && "hidden",
          drag.destination() === root() &&
            "rounded-sm ring-1 ring-inset ring-primary/50",
        ]}
        elementRef={(element) => {
          state.viewport = element;
        }}
        listRef={(handle) => {
          state.list = handle;
        }}
        onPointerDown={drag.pointerDown}
        onDragOver={(e) => { if (props.transfer) e.preventDefault(); }}
        onDrop={async (e) => {
          const transfer = props.transfer;
          if (!transfer) return;
          e.preventDefault();
          if (held()) return;
          const files = [...(e.dataTransfer?.files ?? [])];
          if (!files.length) return;
          // Drop onto the actual hovered directory (elementFromPoint row).
          const hitPath = document.elementFromPoint(e.clientX, e.clientY)?.closest?.("[data-fs-path]")?.getAttribute("data-fs-path") ?? null;
          const dest = hitPath ? (isDirectory(hitPath) ? hitPath : parentDir(hitPath, windows, root())) : root();
          if (!isWithinRoot(dest, root())) { reportError("Drop destination is outside the explorer root"); return; }
          try {
            const result = await transfer.upload(files, dest);
            if (!explorer.isCurrent(explorer.id() ?? "")) return;
            if (result.failed.length) reportError(`Upload failed for ${result.failed.length} file(s)`);
            refresh();
          } catch (err) {
            if ((err as { name?: string })?.name === "AbortError") return;
            reportError(err);
          }
        }}
        onContextMenu={onContextMenu}
      >
        {renderRow}
      </VirtualList>
      <MenuPopup
        anchor={contextOpen() ? context()?.anchor : undefined}
        class="[--menu-content-min-width:11rem] p-1"
        onClose={() => setContextOpen(false)}
        onExit={() => setContext(undefined)}
      >
        {() => (
          <MenuActions
            actions={() => {
              const menu = context();
              return menu ? menuActions(menu) : [];
            }}
          />
        )}
      </MenuPopup>
      <Show when={drag.label()}>
        <div
          ref={drag.ghostRef}
          class="pointer-events-none fixed top-0 left-0 z-50 flex items-center gap-1.5 rounded-sm border border-border/70 bg-card/95 px-2 py-1 text-[12px] text-foreground shadow-md"
        >
          {drag.label()}
        </div>
      </Show>
    </div>
  );
}
