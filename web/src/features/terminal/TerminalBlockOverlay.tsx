import { Icon } from "@/ui/Icon";
import { homeRelativePath } from "@/core/homeRelativePath";
import "@/features/terminal/block/block.css";
import { Clock01Icon, CommandLineIcon } from "@hugeicons/core-free-icons";
import type { PositionedBlock, VisibleBlocks } from "@/features/terminal/block/lib/blockTypes";
import { ensureGhosttyBlocks } from "@/features/terminal/ghostty/ghosttyBlockSessions";
import { ghosttyBlockCellHeight, submitToGhosttySession } from "@/features/terminal/ghostty/ghosttySession";
import { homeDir } from "@tauri-apps/api/path";
import { createEffect, createSignal, For, flush, onSettled, Show, untrack } from "solid-js";
import { BlockSearch, Toolbar, Watermark } from "./TerminalBlockChrome";

const EMPTY: VisibleBlocks = { blocks: [], sticky: null, generation: 0 };

function formatTime(ms: number): string {
  const date = new Date(ms);
  const hour = String(date.getHours()).padStart(2, "0");
  const minute = String(date.getMinutes()).padStart(2, "0");
  return `${hour}:${minute}`;
}

function sameBlock(
  a: PositionedBlock | null,
  b: PositionedBlock | null,
): boolean {
  return (
    a === b ||
    (!!a &&
      !!b &&
      a.id === b.id &&
      a.command === b.command &&
      a.canRerun === b.canRerun &&
      a.cwd === b.cwd &&
      a.exitCode === b.exitCode &&
      a.running === b.running &&
      a.ok === b.ok &&
      a.startedAt === b.startedAt &&
      a.finishedAt === b.finishedAt &&
      a.top === b.top &&
      a.bottom === b.bottom &&
      a.headerTop === b.headerTop)
  );
}

function sameViewport(a: VisibleBlocks, b: VisibleBlocks) {
  return (
    a.generation === b.generation &&
    sameBlock(a.sticky, b.sticky) &&
    a.blocks.length === b.blocks.length &&
    a.blocks.every((block, index) => sameBlock(block, b.blocks[index]))
  );
}

let homeDirectory: Promise<string | null> | undefined;
function getHomeDirectory() {
  homeDirectory ??= homeDir()
    .then((home) => home.replace(/\\/g, "/").replace(/\/+$/, ""))
    .catch(() => null);
  return homeDirectory;
}

export default function TerminalBlockOverlay(props: {
  leafId: number;
  visible: boolean;
}) {
  const leafId = untrack(() => props.leafId);
  const state = ensureGhosttyBlocks(leafId);
  const [viewport, setViewport] = createSignal(EMPTY);
  const [prompt, setPrompt] = createSignal(false);
  const [searchId, setSearchId] = createSignal<string>();
  const [home, setHome] = createSignal<string | null>(null);
  let last = EMPTY;

  onSettled(() => {
    let active = true;
    void getHomeDirectory().then((directory) => {
      if (active) setHome(directory);
    });
    const updateMode = () => setPrompt(state.getMode() === "prompt");
    const unsubscribeMode = state.subscribeMode(updateMode);
    updateMode();
    const updateViewport = () => {
      const next =
        state.controller?.visibleBlocks(ghosttyBlockCellHeight(leafId)) ??
        EMPTY;
      if (sameViewport(last, next)) return false;
      if (last.generation !== next.generation) setSearchId(undefined);
      last = next;
      setViewport(next);
      return true;
    };
    const unsubscribeViewport = state.subscribeViewport(() => {
      // Commit changed chrome in the frame that draws its terminal cells.
      if (updateViewport()) flush();
    });
    updateViewport();
    return () => {
      active = false;
      unsubscribeMode();
      unsubscribeViewport();
    };
  });

  const clear = () => state.controller?.clearSearch();
  const closeSearch = () => {
    clear();
    setSearchId(undefined);
  };
  const restoreFocus = () => {
    if (state.getMode() === "prompt") state.focus?.();
  };
  createEffect(
    () => props.visible,
    (visible) => {
      if (!visible && searchId() !== undefined) closeSearch();
    },
  );

  const toolbar = {
    prompt,
    state,
    onRunAgain: (command: string) => submitToGhosttySession(leafId, command),
    onSearch: (id: string) => {
      clear();
      setSearchId(id);
    },
    onRestoreFocus: restoreFocus,
  };

  return (
    <>
      <Watermark state={state} />
      <Show when={props.visible}>
        <div class="pointer-events-none absolute inset-0 z-10 overflow-hidden">
          <For each={viewport().blocks} keyed={(block) => block.id}>
            {(block) => (
              <Show when={!block().running}>
                <div
                  class={{ "bt-divider": true, "bt-divider-fail": !block().ok }}
                  style={{ top: `${block().bottom}px` }}
                />
                <div class="bt-bar" style={{ top: `${block().headerTop}px` }}>
                  <span class="bt-head-meta">
                    <Show when={block().cwd}>
                      <span class="bt-cwd">
                        {homeRelativePath(block().cwd, home())}
                      </span>
                    </Show>
                    <span class="bt-clock">
                      <Icon icon={Clock01Icon} size={11} strokeWidth={1.75} />
                      {formatTime(block().startedAt)}
                    </span>
                  </span>
                  <Toolbar block={block} {...toolbar} />
                </div>
              </Show>
            )}
          </For>
          <Show when={viewport().sticky}>
            {(block) => (
              <div class="bt-sticky">
                <Icon
                  class="bt-sticky-icon"
                  icon={CommandLineIcon}
                  size={12}
                  strokeWidth={1.75}
                />
                <span class="bt-sticky-cmd">
                  {block().command || "command"}
                </span>
                <Toolbar block={block} {...toolbar} />
              </div>
            )}
          </Show>
          <Show when={searchId()} keyed>
            {(id) => (
              <BlockSearch
                clearSearch={clear}
                searchBlock={(query, signal) =>
                  state.controller?.searchBlock(id, query, signal) ??
                  Promise.resolve([])
                }
                revealMatch={(match) => state.controller?.revealMatch(match)}
                onClose={() => {
                  closeSearch();
                  restoreFocus();
                }}
              />
            )}
          </Show>
        </div>
      </Show>
    </>
  );
}

