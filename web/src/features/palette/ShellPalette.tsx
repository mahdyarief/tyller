import { Dialog } from "@/ui/dialog";
import { Icon } from "@/ui/Icon";
import "@/ui/scroll-area.css";
import { AlertCircleIcon, CommandIcon, SearchIcon } from "@hugeicons/core-free-icons";
import { For, Show } from "solid-js";
import { createPaletteSearch } from "./paletteSearch";
import type { Props } from "./paletteSearch";
import { createPaletteRows } from "./paletteRows";
import { PaletteIcon, KeyHint } from "./PaletteDecorations";

const PLACEHOLDER = {
  commands: "Type a command, / for files, > for history, # to find in files",
  help: "Type a command, / for files, > for history, # to find in files",
  files: "Go to file... (add :line to jump)",
  content: "Find text in files...",
  history: "Search command history...",
  themes: "Search themes...",
};

export function ShellPalette(props: Props) {
  const paletteSearch: ReturnType<typeof createPaletteSearch> = createPaletteSearch(props);
  const { mode, results, scopeKey, failed, changePage, query, setQuery, listId, page, setSelected } = paletteSearch;
  const paletteRows: ReturnType<typeof createPaletteRows> = createPaletteRows(props, paletteSearch);
  const { keyDown, selectedId, groups, optionId, active } = paletteRows;

  return (
    <Dialog
      title="Command Palette"
      hideHeader
      showCloseButton={false}
      description="Run a command, switch theme, or search your workspace."
      shortcutScope="command-palette"
      initialFocus={() => paletteSearch.input}
      onDismiss={props.onDismiss}
      onEscapeKeyDown={(event) => {
        if (event.isComposing || event.keyCode === 229) {
          event.preventDefault();
        } else if (page() === "themes") {
          event.preventDefault();
          changePage("root");
        }
      }}
      onKeyDown={keyDown}
      class="w-[min(680px,calc(100vw-32px))] overflow-hidden p-0"
    >
      <div class="flex flex-col overflow-hidden rounded-lg p-1">
        <div class="p-1 pb-0">
          <div class="relative flex h-7 w-full items-center rounded-md border border-transparent bg-input/50 pl-3">
            <Icon
              icon={SearchIcon}
              size={16}
              strokeWidth={2}
              class="shrink-0 opacity-50"
            />
            <paletteSearch.input
              ref={paletteSearch.input}
              id="tyller-command-palette-input"
              type="text"
              role="combobox"
              aria-label="Search commands and workspace"
              aria-autocomplete="list"
              aria-expanded="true"
              aria-controls={listId}
              aria-activedescendant={selectedId()}
              value={query()}
              placeholder={PLACEHOLDER[mode()]}
              onInput={(event) => setQuery(event.currentTarget.value)}
              class="w-full text-xs outline-hidden"
            />
          </div>
        </div>
        <div
          id={listId}
          role="listbox"
          data-slot="scroll-area-viewport"
          aria-label="Results"
          class={[
            "scroll-py-1 overflow-x-hidden overflow-y-auto pr-3",
            mode() === "files" ? "h-[372px]" : "max-h-[420px]",
          ]}
        >
          <For each={groups()} keyed={(group) => group.key ?? group.heading}>
            {(group) => (
              // biome-ignore lint/a11y/useSemanticElements: A listbox group organizes options without introducing form controls.
              <div
                role="group"
                aria-label={group().heading}
                class="overflow-hidden p-1.5 text-foreground"
              >
                <Show when={group().heading}>
                  <div
                    aria-hidden="true"
                    class="px-3 py-2 text-xs font-medium text-muted-foreground"
                  >
                    {group().heading}
                  </div>
                </Show>
                <Show when={group().status}>
                  <div
                    role="status"
                    class={[
                      "flex items-center gap-2 px-3 py-2 text-[12.5px]",
                      failed() ? "text-destructive" : "text-muted-foreground",
                    ]}
                  >
                    <Show when={failed()}>
                      <PaletteIcon
                        icon={AlertCircleIcon}
                        class="text-destructive"
                      />
                    </Show>
                    {group().status}
                  </div>
                </Show>
                <For each={group().rows} keyed={(row) => row.id}>
                  {(row) => (
                    <button
                      type="button"
                      tabindex={-1}
                      id={optionId(row())}
                      role="option"
                      aria-selected={
                        active()?.id === row().id ? "true" : "false"
                      }
                      aria-disabled={row().select ? undefined : "true"}
                      disabled={!row().select}
                      onMouseDown={(event) => event.preventDefault()}
                      onPointerMove={() => {
                        if (row().select) setSelected(row().id);
                      }}
                      onClick={(event) =>
                        row().select?.(event.metaKey || event.ctrlKey)
                      }
                      class={[
                        "group/command-item relative flex w-full cursor-default h-7 items-center rounded-md px-2.5 text-left text-xs pointer-coarse:h-8 font-medium outline-hidden select-none aria-selected:bg-muted aria-selected:text-foreground disabled:pointer-events-none disabled:opacity-50 [&_svg]:pointer-events-none [&_svg]:shrink-0",
                        row().file ? "gap-2.5" : "gap-2",
                      ]}
                    >
                      {row().content()}
                    </button>
                  )}
                </For>
              </div>
            )}
          </For>
          <Show
            when={
              mode() === "commands" &&
              results().commands?.scope === scopeKey() &&
              groups().length === 0
            }
          >
            <div
              role="status"
              class="flex flex-col items-center gap-2 px-4 py-10 text-center text-xs text-muted-foreground"
            >
              <Icon icon={CommandIcon} size={18} strokeWidth={1.5} />
              <span>No commands found. Type ? to see search modes.</span>
            </div>
          </Show>
        </div>
        <Show when={mode() === "files"}>
          <div class="flex h-8 shrink-0 items-center gap-4 border-t border-border/50 px-4 text-[11px] text-muted-foreground">
            <span class="inline-flex items-center gap-1.5">
              <KeyHint footer>↑↓</KeyHint>navigate
            </span>
            <span class="inline-flex items-center gap-1.5">
              <KeyHint footer>↵</KeyHint>open
            </span>
            <span class="inline-flex items-center gap-1.5">
              <KeyHint footer>:42</KeyHint>go to line
            </span>
          </div>
        </Show>
      </div>
    </Dialog>
  );
}

export type { PaletteAction } from "./paletteSearch";
