import type { AppWorkers } from "@/app/appWorkers";
import { reportError } from "@/app/close";
import {
  commands,
  type WorkspaceCommand_Deserialize,
  type WorkspaceEnv,
} from "@/core/commands";
import { useTopic } from "@/core/state";
import { installControlBridge } from "@/features/control";
import { explorerViewRoot } from "@/features/explorer/lib/cwdFollow";
import { activeTerminalCwd } from "@/features/input-bar";
import {
  type CardDrop,
  type CardNode,
  createPaneRuntime,
  dropEdge,
  type Edge,
  MAX_CARDS,
} from "@/features/panes";
import { createMemo, createSignal } from "solid-js";

/** The cards of the shown main tab, and the pane runtime with its control bridge. */
export function createAppCards(app: AppWorkers) {
  const {
    meta,
    space,
    remote,
    drawerMode,
    workspaceAvailable,
    props,
    workspace,
    refs,
    later,
  } = app;
  const environmentKey = createMemo(() => {
    const env = meta()?.env;
    if (env?.kind === "wsl") return `wsl:${env.distro}`;
    if (env?.kind === "ssh") return `ssh:${env.host}`;
    return env?.kind;
  });
  const environment = createMemo<WorkspaceEnv | undefined>(() => {
    const key = environmentKey();
    return key === "local"
      ? { kind: "local" }
      : key === undefined
        ? undefined
        : key.startsWith("wsl:")
          ? { kind: "wsl", distro: key.slice(4) }
          : { kind: "ssh", host: key.slice(4) };
  });
  later.environment = environment;
  const sshHost = () => {
    const env = environment();
    return env?.kind === "ssh" ? env.host : null;
  };
  const active = createMemo(() =>
    space()?.tabs.find((tab) => tab.id === space()?.activeTabId),
  );
  /** A change of the cards; on a page it waits for the ones before it. */
  const cardCommand = (command: WorkspaceCommand_Deserialize): Promise<boolean> =>
    remote
      ? (later.remoteTabs?.run(command) ?? Promise.resolve(false))
      : commands.workspaceCommand(command).then(
          () => true,
          (error) => {
            reportError(error);
            return false;
          },
        );
  /** The tab in front of the first card that is not in use. */
  const secondaryTabId = () => {
    const current = later.cards.cardOf(space()?.activeTabId ?? undefined);
    return (
      later.cards.layout()?.cards.find((card) => card !== current)?.activeTabId ??
      null
    );
  };
  const splitTab = async (tabId: number, edge: Edge, targetId?: number) => {
    const own = later.cards.cardOf(tabId);
    const target = targetId ?? own?.tabs.find((id) => id !== tabId);
    return (
      target !== undefined &&
      cardCommand({ kind: "splitCard", tabId, targetTabId: target, edge })
    );
  };
  /** A page may open only folders inside the Space's own. */
  const openable = (folder: string | null) => {
    if (!remote) return folder;
    const top = meta()?.root;
    return top ? explorerViewRoot(folder, top) : null;
  };
  const openMainTab = () => {
    app.uncover();
    cardCommand({
      kind: "openWorkspace",
      spaceId: meta()?.id ?? "",
      cwd: openable(later.root()),
    });
  };
  /** Opens a terminal in a card of its own beside the card that shows `tabId`,
   * in the same folder. */
  const openBeside = async (tabId: number, edge: "right" | "down") => {
    if ((later.cards.layout()?.cards.length ?? 0) >= MAX_CARDS) return;
    const tab = space()?.tabs.find((item) => item.id === tabId);
    // As upstream: a private terminal shares its main tab with no other.
    if (tab?.kind === "terminal" && tab.private) {
      const direction = edge === "right" ? "row" : "col";
      await commands
        .workspacePane(tabId, { kind: "split", direction })
        .catch(reportError);
      return;
    }
    const id = await commands
      .workspaceCommand({
        kind: "openTab",
        spaceId: meta()?.id ?? "",
        activate: false,
        tab: {
          kind: "terminal",
          cwd: openable(activeTerminalCwd(tab) ?? later.root()),
          blocks: false,
          private: false,
        },
      })
      .catch(reportError);
    if (typeof id !== "number") return;
    await splitTab(id, edge, tabId);
    later.cards.setMax(undefined);
    later.focusTab(id);
  };
  /** Splits a tab off its card, or opens a terminal beside a tab that is alone. */
  const splitOrOpen = async (tabId: number, edge: "right" | "down") => {
    if (later.cards.cardOf(tabId)?.tabs.length === 1) return openBeside(tabId, edge);
    if (await splitTab(tabId, edge)) later.focusTab(tabId);
  };
  /** The key splits the card; a tab with splits of its own goes on splitting inside. */
  const splitByKey = (edge: "right" | "down") => {
    const tab = active();
    if (!tab) return;
    if (drawerMode() || (tab.kind === "terminal" && tab.tree.kind === "split"))
      later.pane({ kind: "split", direction: edge === "right" ? "row" : "col" });
    else void openBeside(tab.id, edge);
  };
  const placeTab = (
    tabId: number,
    targetTabId: number,
    edge: "before" | "after" = "after",
  ) => cardCommand({ kind: "placeTab", tabId, targetTabId, edge });
  const joinCard = async (tabId: number, card: CardNode | undefined) => {
    const last = card?.tabs.at(-1);
    if (last !== undefined && (await placeTab(tabId, last))) later.focusTab(tabId);
  };
  /** The main tab in front has several cards; a phone shows them as one. */
  const hasCards = () => {
    const id = later.shownTabId() ?? -1;
    return !!later.shownView()?.tabGroups?.find((group) => group.tabs.includes(id))?.layout;
  };
  /** Undoes a split: every tab of the card goes to the card beside it. */
  const joinWithNeighbour = async (tabId: number) => {
    // On a phone the tab in front stays there, whichever tab the menu was of.
    const activate = !drawerMode();
    const own = later.cards.cardOf(tabId)?.tabs.slice() ?? [];
    const run = () => cardCommand({ kind: "joinCard", tabId, activate });
    if (!(await later.cards.join(tabId, run)) || !activate) return;
    // The button had the keyboard and is gone with its card.
    for (let wait = 0; wait < 60; wait++) {
      const card = later.cards.cardOf(tabId);
      if (later.shownTabId() === tabId && card?.tabs.some((id) => !own.includes(id))) break;
      await new Promise((done) => setTimeout(done, 25));
    }
    await new Promise((done) => requestAnimationFrame(done));
    if (later.shownTabId() === tabId) paneRuntime.focusTab(tabId);
  };
  const nextCard = (delta = 1) => {
    const all = later.cards.layout()?.cards ?? [];
    const at = all.findIndex((card) =>
      card.tabs.includes(space()?.activeTabId ?? -1),
    );
    return all[(at + delta + all.length) % all.length];
  };
  /** Resolves when the tab is in front and its terminal has the keyboard, so
   * that a menu or dialog opened next keeps it. */
  const useCardOf = async (id: number | null) => {
    if (id === null || id === later.shownTabId()) return;
    later.focusTab(id);
    for (let wait = 0; wait < 60 && later.shownTabId() !== id; wait++)
      await new Promise((done) => setTimeout(done, 25));
    await new Promise((done) => requestAnimationFrame(done));
  };
  const resizeCards = (splitId: number, ratios: number[]) =>
    cardCommand({
      kind: "resizeCards",
      spaceId: meta()?.id ?? "",
      splitId,
      ratios,
    });
  const [cardDrop, setCardDrop] = createSignal<CardDrop>();
  /** What a tab dropped at this point of the cards does. */
  const dropAt = ({ x, y }: { x: number; y: number }): CardDrop | undefined => {
    for (const frame of refs.surface.querySelectorAll<HTMLElement>("[data-card]")) {
      const box = frame.getBoundingClientRect();
      if (x < box.left || x > box.right || y < box.top || y > box.bottom)
        continue;
      const bar = frame.firstElementChild?.getBoundingClientRect().height ?? 0;
      return {
        card: Number(frame.dataset.card),
        edge:
          y < box.top + bar
            ? "center"
            : dropEdge(new DOMRect(box.x, box.y + bar, box.width, box.height - bar), x, y),
      };
    }
  };
  /** Nothing happens where the drop would leave the cards as they are. */
  const usefulDrop = (tabId: number, drop: CardDrop | undefined) => {
    const own = later.cards.cardOf(tabId);
    const same = drop !== undefined && !!own?.tabs.includes(drop.card);
    if (!drop || !own || (same && (drop.edge === "center" || own.tabs.length === 1)))
      return;
    const full = (later.cards.layout()?.cards.length ?? 0) >= MAX_CARDS;
    if (drawerMode()) return;
    return drop.edge !== "center" && full && own.tabs.length > 1 ? undefined : drop;
  };
  const paneRuntime = createPaneRuntime(active, () => meta()?.id);
  if (workspaceAvailable) {
    const pageRequests = remote ? useTopic("control-requests") : undefined;
    installControlBridge({
      requests: pageRequests && (() => pageRequests.value),
      toolView: () => {
        const secondary = secondaryTabId();
        const top = later.cards.layout()?.dividers[0]?.split;
        return {
          space: meta()?.id ?? "",
          tabs: space()?.tabs ?? [],
          active: space()?.activeTabId ?? undefined,
          secondary,
          ratio: top?.ratios[0] ?? 0.5,
          split: (id) => {
            const current = space()?.activeTabId;
            if (current == null) return;
            if (id !== null)
              void (later.cards.many()
                ? undefined
                : splitTab(id, "right", current));
            else
              for (const tab of later.cards.cardOf(secondary ?? undefined)?.tabs ?? [])
                void placeTab(tab, current);
          },
          resize: (ratio) => {
            if (top?.ratios.length === 2)
              void resizeCards(top.id, [ratio, 1 - ratio]);
          },
          focus: async (tabId) =>
            commands.workspaceCommand({ kind: "focusTab", tabId }),
        };
      },
      secondary: !!props.spaceWindowId,
      ready: () => workspace()?.activeId != null,
      navigate: paneRuntime.navigateEditor,
      // A page has no list of editors in other spaces, only its own tabs.
      editor: (spaceId, path) => remote
        ? meta()?.id===spaceId
          ? space()?.tabs.find((tab) => tab.kind==="editor" && tab.path===path)?.id
          : undefined
        : workspace()?.openEditors?.find(
        (entry) => entry.spaceId===spaceId && entry.tab.kind==="editor" && entry.tab.path===path
      )?.tab.id,
      beside: (spaceId,origin,tabId)=>{
        if (meta()?.id!==spaceId || space()?.activeTabId!==origin ||
            window.innerWidth<900 || origin===null || later.cards.many()) return false;
        void splitTab(tabId, "right", origin);
        return true;
      },
    });
  }
  return {
    active,
    environment,
    sshHost,
    environmentKey,
    paneRuntime,
    nextCard,
    splitByKey,
    hasCards,
    joinWithNeighbour,
    joinCard,
    splitTab,
    openMainTab,
    splitOrOpen,
    useCardOf,
    placeTab,
    usefulDrop,
    dropAt,
    setCardDrop,
    openable,
    cardDrop,
    openBeside,
    resizeCards,
  };
}

export type AppCards = AppWorkers & ReturnType<typeof createAppCards>;
