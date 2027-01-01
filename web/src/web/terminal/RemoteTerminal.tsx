import type { Settings_Serialize, WorkspaceEnv } from "@/core/commands";
import type { RemoteContext } from "@/core/remoteWorkspace";
import type { PaneCapabilities } from "@/features/panes";
import {
  EndedTerminal,
  type WorkerEnd,
} from "@/features/terminal/EndedTerminal";
import type { TerminalLinkHit } from "@/features/terminal/ghostty/core/terminalLinks";
import {
  createTerminalActivity,
  createTerminalVisualSettings,
  TerminalAccessibleOutput,
  TerminalActivity,
} from "@/features/terminal/remote";
import type { RemoteTab } from "@/web/tabs";
import {
  createEffect,
  createMemo,
  createSignal,
  Loading,
  onSettled,
  Show,
  untrack,
} from "solid-js";
import { Connecting, createSlow } from "./Connecting";
import {
  finishWarm,
  hurryWarm,
  keepHidden,
  MAX_HIDDEN,
  offerWarm,
  showPane,
  type WarmPane,
} from "./hiddenPanes";
import type { RemoteOutput } from "./output";
import { RemoteTerminal } from "./RemoteTerminalPane";
import { registerRemotePty } from "./remoteFileDrop";

export { RemoteTerminal } from "./RemoteTerminalPane";
export { isAwayFromBottom } from "./view";

type RemoteTabsApi = typeof import("@/web/tabs");
type ScopedTabs = ReturnType<RemoteTabsApi["createTabsSnapshot"]>;

/**
 * Remote terminal: matched by `(spaceId, tabId)` against the live scoped tabs
 * snapshot, never by title. No PTY yet says "Connecting..."; one that is gone
 * keeps its last screen while shown, with a line that says what happened;
 * input/resize follow the grant matrix.
 */
export function RemoteTerminalView(props: {
  registerCapabilities?: (value: PaneCapabilities["terminal"]) => () => void;
  tabId: number;
  leafId: number;
  visible: boolean;
  allowInput?: (bytes: Uint8Array, paste?: boolean) => boolean;
  focused: boolean;
  spaceId: () => string | null;
  scopedTabs?: Pick<ScopedTabs, "snapshot">;
  context: RemoteContext | null;
  grant: RemoteContext["grant"];
  typingBar?: boolean;
  preferences?: () => Settings_Serialize | undefined;
  cursorStyle?: "block" | "underline" | "bar";
  cursorBlink?: boolean;
  smartCopyPaste?: boolean;
  /** Place among the hidden panes to draw ahead of a visit; none: not at all. */
  warmRank?: number;
  /** Draw ahead only while fewer hidden panes than this are kept. */
  warmLimit?: number;
  /** Its Space was just chosen: draw it now, while the host switches. */
  warmNow?: boolean;
  /** A restored pane no window has opened yet: asks the host to open it. */
  onPending?: (tabId: number) => void;
  /** Why this pane's terminal is gone, when it was a worker's. */
  workerEnd?: WorkerEnd;
  onOpenTask?: (runId: string) => void;
  onClose?: () => void;
  /** Where the shown Space's files are; without it links are not opened. */
  env?: () => WorkspaceEnv | undefined;
}) {
  const visuals = props.preferences
    ? createTerminalVisualSettings(false, props.preferences)
    : undefined;
  const activity = createTerminalActivity();
  const [output, setOutput] = createSignal<RemoteOutput | null>(null);
  const current = () => (props.focused && props.visible ? output() : null);
  onSettled(() =>
    props.registerCapabilities?.({
      get search() {
        return current()?.target;
      },
      get navigateBlocks() {
        return current()?.navigateBlocks;
      },
      scrollToBottom: () => current()?.model.scrollToBottom(),
      focus: () => current()?.target.focus(),
    }),
  );
  // The PTY this pane last showed; it stays open while the pane is hidden.
  const [kept, setKept] = createSignal<number | null>(null);
  const ptyOf = (tab: RemoteTab | undefined) =>
    tab?.panes?.find((entry) => entry.leafId === props.leafId)?.ptyId ?? null;
  const gone = (tab: RemoteTab | undefined) =>
    tab?.panes?.find((entry) => entry.leafId === props.leafId)?.ended === true;
  const findTab = () => {
    const id = props.spaceId();
    if (!id) return undefined;
    return props.scopedTabs
      ?.snapshot()
      ?.tabs.find(
        (entry) =>
          entry.kind === "terminal" &&
          entry.spaceId === id &&
          entry.id === props.tabId,
      );
  };
  const liveTab = createMemo<RemoteTab | undefined>(() => {
    if (!props.visible && kept() === null) return undefined;
    const tab = findTab();
    return props.visible || ptyOf(tab) === kept() ? tab : undefined;
  });
  // A split can show multiple leaves. Never substitute the active PTY of
  // another leaf while this one is pending or hidden.
  const ptyId = createMemo((last?: number | null): number | null => {
    const tab = liveTab();
    const live = ptyOf(tab);
    // The screen of a terminal that ended stays while it is shown.
    return live ?? (gone(tab) ? (last ?? null) : null);
  });
  const openLink = (hit: TerminalLinkHit) => {
    const spaceId = props.spaceId();
    const env = props.env?.();
    const shown = ptyId();
    if (!spaceId || !env || !props.visible) return;
    const isCurrent = () =>
      props.visible && props.spaceId() === spaceId && ptyId() === shown;
    // shortcut: the tab's folder, not the folder of this pane of a split; take
    // the pane's when the host sends one per pane.
    const cwd = liveTab()?.cwd ?? null;
    void import("@/features/terminal/openTerminalLink").then(
      ({ openTerminalLink }) =>
        openTerminalLink(
          hit,
          { cwd, focus: () => {}, isCurrent },
          spaceId,
          env,
        ),
    );
  };
  const agentActive = () => {
    const agent = liveTab()?.agent;
    return !!agent && (agent.pane === undefined || agent.pane === props.leafId);
  };
  const [exited, setExited] = createSignal<number | null>(null);
  const over = () =>
    gone(liveTab()) || (ptyId() !== null && exited() === ptyId());
  // The host tells the reason a moment later, or closes the tab.
  const slowOver = createSlow(over);
  const ended = () => over() && (!!props.workerEnd || slowOver());
  const endedLine = () => (
    <Show when={ended()}>
      <EndedTerminal
        end={props.workerEnd}
        onOpenTask={props.onOpenTask}
        onClose={props.onClose}
      />
    </Show>
  );
  createEffect(
    () => [ptyId(), props.visible] as const,
    ([id, visible]) => {
      if (visible || id === null) setKept(id);
      if (visible && id !== null) setSeen(id);
    },
  );
  // The PTY this pane was shown or drawn ahead with: not drawn ahead again.
  const [seen, setSeen] = createSignal<number | null>(null);
  const [warming, setWarming] = createSignal(false);
  let warmed = false;
  let endWarm: ((drawn: boolean) => void) | null = null;
  let queued: WarmPane | null = null;
  /** Drawn before and still kept: a new drawing does not close it. */
  let redrawing = false;
  const unseenPty = createMemo(() => {
    if (props.visible || props.warmRank === undefined) return null;
    const id = ptyOf(findTab());
    return id === seen() ? null : id;
  });
  createEffect(unseenPty, (id) => {
    if (id === null) return;
    const end = (drawn: boolean) => {
      setSeen(id);
      setWarming(false);
      if (!drawn && !redrawing) setKept(null);
      finishWarm(pane);
    };
    const pane: WarmPane = {
      rank: () => untrack(() => props.warmRank ?? 0),
      limit: () =>
        untrack(() =>
          kept() === id ? Infinity : (props.warmLimit ?? MAX_HIDDEN),
        ),
      start: () => {
        redrawing = untrack(kept) === id;
        // One the owner chose counts as visited: it is not the first to go.
        warmed = !untrack(() => props.warmNow);
        setKept(id);
        setWarming(true);
      },
      stop: () => {
        setWarming(false);
        // The owner opened this very pane: its stream goes on.
        if (!redrawing && !untrack(() => props.visible)) setKept(null);
      },
      giveUp: () => end(false),
    };
    endWarm = end;
    queued = pane;
    const withdraw = offerWarm(pane);
    return () => {
      endWarm = null;
      queued = null;
      withdraw();
    };
  });
  createEffect(
    () => props.warmNow === true && unseenPty() !== null,
    (now) => {
      if (now && queued) hurryWarm(queued);
    },
  );
  let onScreen: ReturnType<typeof showPane> | null = null;
  createEffect(
    () => props.visible && ptyId() !== null,
    (shown) => {
      if (!shown) return;
      warmed = false;
      const pane = showPane();
      onScreen = pane;
      return () => {
        onScreen = null;
        pane.gone();
      };
    },
  );
  // A memo, so another pane's switch does not count as hiding this one again.
  const hiddenPty = createMemo(() => (props.visible ? null : ptyId()));
  createEffect(hiddenPty, (id) => {
    if (id === null) return;
    return keepHidden(() => setKept(null), warmed);
  });
  // A split moves the pane: the same terminal must not register again, because
  // letting go of it drops its model and with it "ready for text".
  const registered = createMemo(
    () => [props.visible ? ptyId() : null, props.leafId] as const,
    { equals: (a, b) => a[0] === b[0] && a[1] === b[1] },
  );
  createEffect(registered, ([id, leaf]) => {
    const ctx = props.context;
    if (id == null || leaf == null) return;
    return registerRemotePty(leaf, {
      ptyId: id,
      documentNonce: ctx?.documentNonce ?? "",
      session: ctx?.session.id,
    });
  });
  return (
    <Show when={liveTab()} fallback={props.visible && <Connecting />}>
      <Show
        when={ptyId() !== null}
        fallback={
          <Show
            when={over()}
            fallback={
              <Connecting
                onMount={() => {
                  const id = liveTab()?.id;
                  if (id !== undefined) props.onPending?.(id);
                }}
              />
            }
          >
            <div class="flex h-full flex-col justify-end">{endedLine()}</div>
          </Show>
        }
      >
        <Show when={ptyId()} keyed>
          {(id) => (
            <div class="flex h-full min-h-0 flex-col">
              <div class="relative min-h-0 flex-1">
                <Show when={current() && !over()}>
                  <TerminalActivity activity={activity} focused />
                </Show>
                <Show when={current()} keyed>
                  {(view) => (
                    <TerminalAccessibleOutput
                      model={view.model}
                      visible
                      focused
                      onExit={view.target.focus}
                    />
                  )}
                </Show>
                <Loading>
                  <RemoteTerminal
                    ptyId={id}
                    onOutput={setOutput}
                    activity={activity}
                    agentActive={agentActive()}
                    leafId={props.leafId}
                    allowInput={props.allowInput}
                    focused={props.focused}
                    hidden={!props.visible}
                    warm={warming()}
                    onStream={(state) => {
                      onScreen?.drawn(state === "drawn");
                      if (warming() && state !== "opening")
                        endWarm?.(state === "drawn");
                    }}
                    onExit={() => setExited(id)}
                    ended={over()}
                    onStale={() => setSeen(null)}
                    blocks={liveTab()?.mode === "blocks"}
                    typing={props.grant.input && !over()}
                    typingBar={props.typingBar && !over()}
                    canResize={props.grant.input}
                    documentNonce={props.context?.documentNonce ?? ""}
                    session={props.context?.session.id}
                    app
                    font={props.preferences?.() ? visuals?.font() : undefined}
                    scrollback={props.preferences?.()?.terminalScrollback}
                    cursorStyle={props.cursorStyle}
                    cursorBlink={props.cursorBlink}
                    smartCopyPaste={props.smartCopyPaste}
                    onOpenLink={openLink}
                  />
                </Loading>
              </div>
              {endedLine()}
            </div>
          )}
        </Show>
      </Show>
    </Show>
  );
}
