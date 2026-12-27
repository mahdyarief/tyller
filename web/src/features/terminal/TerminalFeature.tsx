import { watchDesktopControl } from "./lib/desktopControl";
import { reportError } from "@/app/close";
import {
  type CloseTarget,
  commands,
  type PaneNode_Serialize,
  type SpaceView_Serialize,
  type WorkspaceEnv,
} from "@/core/commands";
import type { PaneContentRegistry } from "@/features/panes";
import type { BeginEditorNavigation } from "@/features/panes";
import { toast } from "@/ui/toast";
import { quotePathArg, shellDialect } from "@/core/shellQuote";
import { ghosttyBlocks } from "@/features/terminal/ghostty/blockSessionRegistry";
import {
  clearGhosttySession,
  disposeGhosttySession,
  ghosttyPtyIdForLeaf,
  ghosttyReadyForText,
  pasteIntoGhosttySession,
} from "@/features/terminal/ghostty/ghosttySession";
import type { TerminalSearchController } from "@/features/terminal/search/TerminalSearchController";
import {
  type Accessor,
  createSignal,
  Loading,
  lazy,
  onCleanup,
  onSettled,
  untrack,
} from "solid-js";
import { createAgentGroupLauncher } from "./launchAgentGroup";
import type { WorkerEnd } from "./EndedTerminal";
import { TerminalPane, type TerminalPaneHandle } from "./TerminalPane";
import { createTerminalFileDrop } from "./terminalFileDrop";

const BlockPrompt = lazy(() => import("./BlockPrompt"));
const decorations = {
  matchBackground: "#515c6a",
  activeMatchBackground: "#d18616",
  matchOverviewRuler: "#d18616",
  activeMatchColorOverviewRuler: "#d18616",
};

export function createTerminalFeature(options: {
  space: Accessor<SpaceView_Serialize | undefined>;
  spaceId: Accessor<string | undefined>;
  environment: Accessor<WorkspaceEnv | undefined>;
  close(target: CloseTarget): void;
  beginEditorNavigation: BeginEditorNavigation;
  /** Why a worker's pane has no terminal any more. */
  workerEnd?(leafId: number): WorkerEnd | undefined;
  onOpenTask?(runId: string): void;
  /** Frozen dev-server sink (space/pane/instance enriched here). */
  onDevServer?(event: {
    spaceId: string;
    paneId: string;
    ptyInstance: string;
    url: string;
  }): void;
}) {
  const drop = createTerminalFileDrop();
  const launch = createAgentGroupLauncher(options.space, options.spaceId);
  const terminals = new Map<
    number,
    { focused: () => boolean; handle: () => TerminalPaneHandle | null }
  >();
  const unwatch = watchDesktopControl();
  if (unwatch) onCleanup(unwatch);
  const Terminal: NonNullable<PaneContentRegistry["terminal"]> = (props) => {
    const [search, setSearch] = createSignal<TerminalSearchController>();
    const [ptyId, setPtyId] = createSignal<number>();
    let handle: TerminalPaneHandle | null = null;
    const { leafId, tabId } = untrack(() => ({
      leafId: props.leaf.id,
      tabId: props.tab.id,
    }));
    const entry = {
      focused: () => props.focused,
      handle: () => handle,
    };
    terminals.set(leafId, entry);
    onCleanup(() => {
      if (terminals.get(leafId) === entry) terminals.delete(leafId);
    });
    const searchTarget = {
      kind: "terminal" as const,
      setQuery(query: string) {
        if (query)
          search()?.findNext(query, { incremental: true, decorations });
        else search()?.clearDecorations();
      },
      clearQuery: () => search()?.clearDecorations(),
      findNext: (query: string) => search()?.findNext(query, { decorations }),
      findPrevious: (query: string) =>
        search()?.findPrevious(query, { decorations }),
      focus: () => handle?.focus(),
    };
    onSettled(() =>
      props.registerCapabilities({
        focus: () => handle?.focus(),
        get ptyId() {
          return ptyId();
        },
        get search() {
          return search() && searchTarget;
        },
        async insertCommand(text) {
          const terminal = handle;
          const stillFocused = () => handle === terminal && !!props.focused;
          if (!terminal || !stillFocused() || !text) return false;
          const blocks = ghosttyBlocks(leafId);
          const blockPrompt = blocks?.getMode() === "prompt";
          // Plain PTY input must not submit the recalled entry or send control keys.
          const checkedText = blockPrompt
            ? text.replace(/[\n\r\t]/g, "")
            : text;
          if (/\p{Cc}/u.test(checkedText)) {
            toast("Cannot insert command", {
              description: blockPrompt
                ? "The command contains terminal control characters."
                : "The shell prompt accepts a single line without control characters.",
            });
            return false;
          }
          if (blockPrompt) {
            if (!blocks.paste) return false;
            blocks.paste(text);
            return true;
          }
          try {
            const inserted = await terminal.writeAtPrompt(text, stillFocused);
            if (!stillFocused()) return false;
            if (inserted) terminal.focus();
            else
              toast("Terminal is busy", {
                description: "Return to the shell prompt to insert a command.",
              });
            return inserted;
          } catch (error) {
            reportError(error);
            return false;
          }
        },
        clear: () => {
          clearGhosttySession(leafId);
        },
        get navigateBlocks() {
          return props.tab.blocks
            ? (direction: -1 | 1) => {
                ghosttyBlocks(leafId)?.controller?.navigate(direction);
              }
            : undefined;
        },
        selection: () => handle?.getSelection() ?? null,
        scrollToBottom: () => {
          handle?.scrollToBottom();
        },
        writeShellKey: (data: string) => {
          handle?.writeShellKey(data);
        },
        async cd(path) {
          const terminal = handle;
          const id = ghosttyPtyIdForLeaf(leafId);
          if (!terminal || id === null) return;
          const dialect = shellDialect(await commands.ptySessionShell(id));
          if (
            handle !== terminal ||
            !props.focused ||
            ghosttyPtyIdForLeaf(leafId) !== id
          )
            return;
          if (!dialect)
            throw new Error(
              "Directory navigation is unavailable for this shell.",
            );
          const command = `cd${dialect === "cmd" ? " /d" : ""} ${quotePathArg(path, dialect)}\r`;
          if (await terminal.writeAtPrompt(command)) terminal.focus();
          else
            toast("Terminal is busy", {
              description:
                "Open a new tab to go there, or exit the running program.",
            });
        },
      }),
    );
    return (
      <TerminalPane
        leafId={leafId}
        tabId={tabId}
        visible={props.visible}
        focused={props.focused}
        blocks={props.tab.blocks}
        shell={props.tab.shell ?? undefined}
        onDevServer={(event) => {
          const spaceId = options.spaceId();
          if (!spaceId || !options.onDevServer) return;
          options.onDevServer({
            spaceId,
            paneId: String(leafId),
            ptyInstance:
              event.ptyInstance != null ? String(event.ptyInstance) : "",
            url: event.url,
          });
        }}
        initialCwd={props.leaf.cwd ?? props.tab.cwd ?? undefined}
        dropTarget={drop.target() === leafId}
        registerHandle={(_, next) => {
          handle = next;
        }}
        controlId={ptyId()}
        onPty={setPtyId}
        onSearchReady={(_, controller) => setSearch(controller)}
        onCwd={(_, cwd) => {
          void commands
            .workspacePane(tabId, { kind: "setCwd", leafId, cwd })
            .catch(reportError);
        }}
        onExit={() => options.close({ kind: "exitedLeaf", leafId })}
        workerEnd={options.workerEnd?.(leafId)}
        onOpenTask={options.onOpenTask}
        onClose={() => options.close({ kind: "leaf", leafId })}
        beginEditorNavigation={options.beginEditorNavigation}
      />
    );
  };

  function paneLeafIds(tree: PaneNode_Serialize): number[] {
    if (tree.kind === "leaf") return [tree.id];
    return tree.children.flatMap(paneLeafIds);
  }
  /** Whether the text went in. `may` is asked again right before. */
  async function insert(
    tabId: number,
    text: string,
    pane?: number,
    may?: () => boolean,
  ): Promise<boolean> {
    const view = options.space();
    const tab = view?.tabs.find((item) => item.id === tabId);
    if (tab?.kind !== "terminal") {
      toast("Tab is gone", { description: "Nothing was pasted." });
      return false;
    }
    if (tab.private) {
      toast("Tab is private", { description: "Nothing was pasted." });
      return false;
    }
    const leafIds = paneLeafIds(tab.tree);
    let leaf: number | null;
    if (pane !== undefined) {
      if (!leafIds.includes(pane)) {
        toast("Another pane is active", {
          description: "Nothing was pasted.",
        });
        return false;
      }
      leaf = pane;
    } else {
      if (tab.tree.kind !== "leaf") {
        toast("Another pane is active", {
          description: "Nothing was pasted.",
        });
        return false;
      }
      leaf = tab.activeLeafId ?? tab.tree.id;
    }
    if (leaf == null) {
      toast("Tab is gone", { description: "Nothing was pasted." });
      return false;
    }
    try {
      await commands.workspaceCommand({ kind: "focusTab", tabId });
    } catch (error) {
      reportError(error);
      return false;
    }
    if (tab.activeLeafId !== leaf || tab.tree.kind !== "leaf") {
      try {
        await commands.workspacePane(tabId, {
          kind: "focus",
          leafId: leaf,
        });
      } catch (error) {
        reportError(error);
        return false;
      }
    }
    const deadline = Date.now() + 3000;
    let ready = false;
    let active = false;
    for (;;) {
      const currentTab = options.space()?.tabs.find(
        (item) => item.id === tabId,
      );
      active = currentTab?.kind === "terminal" && currentTab.activeLeafId === leaf;
      const current = terminals.get(leaf);
      if (
        active &&
        current?.handle() &&
        current.focused() &&
        ghosttyReadyForText(leaf)
      ) {
        ready = true;
        break;
      }
      if (Date.now() >= deadline) break;
      await new Promise((resolve) => setTimeout(resolve, 15));
    }
    if (!ready) {
      const current = options.space()?.tabs.find((item) => item.id === tabId);
      if (current?.kind !== "terminal") {
        toast("Tab is gone", { description: "Nothing was pasted." });
      } else if (current.private) {
        toast("Tab is private", { description: "Nothing was pasted." });
      } else if (!active) {
        toast("Another pane is active", {
          description: "Nothing was pasted.",
        });
      } else if (!ghosttyReadyForText(leaf)) {
        toast("This terminal is not ready for text.", {
          description: "Nothing was pasted.",
        });
      } else {
        toast("Another pane is active", {
          description: "Nothing was pasted.",
        });
      }
      return false;
    }
    if (may && !may()) return false;
    return pasteIntoGhosttySession(leaf, text);
  }

  return {
    Terminal,
    launch,
    pathDrop: drop,
    insert,
    dispose(leaves: readonly number[]) {
      for (const leaf of leaves) disposeGhosttySession(leaf);
    },
    Prompt(props: { leafId: number; focused: boolean }) {
      return (
        <Loading>
          <BlockPrompt {...props} environment={options.environment()} />
        </Loading>
      );
    },
  };
}
