import {KittyClipboard} from "@/core/oscClipboard";
import { isPrimaryModifierPressed } from "@/core/platform";
import { subscribeRemoteContext } from "@/core/remoteWorkspace";
import { remoteViewers } from "@/core/terminalControl";
import { deferTerminalLinks } from "@/features/terminal/ghostty/core/terminalLinksLoader";
import { GhosttyBlocks } from "@/features/terminal/ghostty/GhosttyBlocks";
import { ensureGhosttyBlocks } from "@/features/terminal/ghostty/ghosttyBlockSessions";
import { measureTerminalFont } from "@/features/terminal/ghostty/gpu/terminalVisuals";
import { TerminalSelectionController } from "@/features/terminal/ghostty/selection/TerminalSelectionController";
import { WebGlCellRenderer } from "@/features/terminal/ghostty/webgl/WebGlCellRenderer";
import { documentQuery, sendResize } from "../api";
import {clipboardOffer} from "./clipboardOffer";
import { RemoteTerminalFeed } from "./feed";
import {
  createRemoteModel,
  fallbackTheme,
  gpuThemeFromRemote,
  loadGhosttyCore,
  WEB_TERMINAL_FONT,
} from "./model";
import { createPaint, type PanePaint } from "./panePaint";
import type { PaneState } from "./paneState";
import { createStream, type PaneStream } from "./paneStream";
import { setRemotePtyModel } from "./remoteFileDrop";
import { rememberScroll, resumeScroll } from "./scrollMemory";
import { resizeToSend } from "./view";

/** Builds the model and the renderer, and follows the host's stream. */
function openStream(
  stream: PaneStream & PanePaint,
  tap: (event: PointerEvent) => void,
) {
  const {
    props,
    colorModel,
    cursorModel,
    refs,
    setMetrics,
    syncGrid,
    setBlockSurface,
    profile,
    hostEl,
    fitScale,
    activate,
    setHasSelection,
    schedule,
    setFitting,
    ptyId,
    setBackground,
    tellColors,
    failed,
    setStatus,
    fits,
    paneGrid,
    setActive,
    scrollKey,
    settleFit,
    cancelReconnect,
    setMessage,
    dispose,
    reconnectLater,
    run,
  } = stream;
  void (async () => {
    try {
      const core = await loadGhosttyCore();
      if (run.disposed) return;
      let controller: GhosttyBlocks | null = null;
      const {session,documentNonce} = props;
      const kitty = new KittyClipboard();
      let receiving = false;
      let mine = false;
      const current = () => !!(mine && props.app && props.typing && props.focused &&
        props.ptyId === ptyId && session && props.session === session &&
        documentNonce && props.documentNonce === documentNonce && !refs.ended &&
        !refs.hidden && !run.disposed && !run.exited && !run.replacing &&
        document.visibilityState !== "hidden");
      const clipboard = clipboardOffer(current);
      run.model = createRemoteModel(core, 80, 24, (event) => {
        controller?.handle(event, "");
        if (receiving && event.type === "clipboard") clipboard.osc52(event.selection,event.data);
      });
      if (props.blocks) controller = new GhosttyBlocks(run.model);
      if (props.blocks && props.leafId != null && controller) {
        const state = ensureGhosttyBlocks(props.leafId);
        state.controller = controller;
        state.model = run.model as never;
      }
      colorModel();
      cursorModel(run.model);
      run.m = await measureTerminalFont(WEB_TERMINAL_FONT);
      if (run.disposed) return;
      refs.fontRef = run.m;
      setMetrics(run.m);
      syncGrid();
      if (controller) {
        setBlockSurface({ controller, cellHeight: run.m.cellHeight });
      }
      const initial = profile();
      if (!initial) return;
      refs.modelRef = run.model;
      run.selectionController = new TerminalSelectionController({
        model: run.model,
        target: refs.input ?? hostEl,
        cellSize: () => ({
          width: refs.cellWidth * fitScale(),
          height: refs.cellHeight * fitScale(),
        }),
        // The selection listens on the input, above the box the links listen
        // on: a press it takes never reaches them.
        shouldIgnoreTarget: () => run.linkPress,
        selectWhileMouseTracking: true,
        touchSelection: true,
        onTouchTap: tap,
        onSelectionPress: activate,
        onChange: () => {
          setHasSelection(run.selectionController?.value != null);
          schedule();
        },
      });
      refs.selectionRef = run.selectionController;
      const shown = run.model;
      if (props.onOpenLink && refs.gridBox) {
        // The unscaled box: its corner is the grid's, and a cell there has
        // the size the pointer sees.
        const box = refs.gridBox;
        // Before the input hears the press: is it a click on a shown link?
        const onPress = (event: PointerEvent) => {
          run.linkPress =
            isPrimaryModifierPressed(event) && box.style.cursor === "pointer";
        };
        box.addEventListener("pointerdown", onPress, true);
        run.unbindLinkPress = () =>
          box.removeEventListener("pointerdown", onPress, true);
        run.links = deferTerminalLinks({
          target: refs.gridBox,
          keyTarget: window,
          isModifier: isPrimaryModifierPressed,
          model: shown,
          // This pane has no scrollbar of its own.
          scrollbar: document.createElement("div"),
          geometry: () => ({
            cellWidth: refs.cellWidth * fitScale(),
            cellHeight: refs.cellHeight * fitScale(),
            shiftY: 0,
            color: `rgb(${run.theme.foreground.join(" ")})`,
          }),
          onActivate: (hit) => props.onOpenLink?.(hit),
        });
      }
      // Showing a hidden pane registers it.
      if (props.leafId != null && !refs.hidden)
        setRemotePtyModel(props.leafId, run.model);
      const feed = new RemoteTerminalFeed(run.model);
      refs.feedRef = feed;
      // No reply sink: replayed output (and live output) sends no replies.
      run.model.setReplySink(null);
      run.connect = () => {
        mine = false;
        kitty.reset();
        stream.setControl("free");
        run.undrawn = false;
        run.drawn = feed.sequence > 0;
        refs.sizeKnown = false;
        refs.lastSent = null;
        setFitting(true);
        props.onStream?.("opening");
        const events = new EventSource(
          `/api/pty/${ptyId}/stream${documentQuery(
            props.documentNonce ?? "",
            props.session,
          )}`,
          { withCredentials: true },
        );
        run.source = events;
        const applyTheme = () => {
          const next = props.app
            ? fallbackTheme()
            : feed.theme
              ? gpuThemeFromRemote(feed.theme, run.theme)
              : run.theme;
          const changed =
            next.background.join() !== run.theme.background.join() ||
            next.foreground.join() !== run.theme.foreground.join() ||
            next.cursor.join() !== run.theme.cursor.join();
          run.theme = next;
          if (props.app) setBackground(`rgb(${next.background.join(" ")})`);
          if (changed) {
            colorModel();
            tellColors();
          }
          const nextProfile = profile();
          if (changed && nextProfile) {
            run.renderer?.configure(nextProfile, schedule, failed);
            schedule();
          }
        };
        events.addEventListener("open", () => {
          if (run.disposed) return;
          setStatus("live");
          tellColors();
        });
        run.reapplyTheme = applyTheme;
        events.addEventListener("control", (event) => {
          if (run.disposed) return;
          refs.lastSent = null;
          const status = (event as MessageEvent<string>).data;
          // Let the viewer toolbar leave the layout before measuring a takeover.
          if (status === "mine") refs.arrived = false;
          if (status === "other") remoteViewers.add(ptyId);
          else remoteViewers.delete(ptyId);
          mine = status === "mine";
          if (!mine) kitty.reset();
          stream.setControl(status);
        });
        events.addEventListener("meta", (event) => {
          if (run.disposed) return;
          try {
            feed.meta(JSON.parse((event as MessageEvent<string>).data));
          } catch {
            return;
          }
          run.replacing = true;
          if (!refs.hidden && fits()) {
            const target = resizeToSend(paneGrid(), null, {
              cols: feed.cols,
              rows: feed.rows,
            });
            if (target) feed.want(target);
          }
          applyTheme();
          setStatus("live");
          // Fit once, now that the shell's size is known.
          refs.sizeKnown = true;
          refs.arrived = true;
          setActive((n) => n + 1);
          schedule();
        });
        events.addEventListener("snapshot", (event) => {
          if (run.disposed) return;
          const msg = event as MessageEvent<string>;
          // Explicit new baseline only: reset here, never on data.
          if (run.model && run.snapshotFeed) {
            rememberScroll(scrollKey, run.model.scrollPosition(), run.snapshotFeed.sequence);
          }
          kitty.reset();
          feed.snapshot(msg.lastEventId, msg.data);
          run.snapshotFeed = feed;
          run.replacing = false;
          run.undrawn = true;
          if (run.model) {
            const offset = resumeScroll(scrollKey, run.model.scrollPosition().history, feed.sequence, feed.truncated);
            if (offset) run.model.scrollTo(offset);
          }
          schedule();
        });
        events.addEventListener("data", (event) => {
          if (run.disposed) return;
          const msg = event as MessageEvent<string>;
          receiving = current();
          try {
            if (!receiving) kitty.reset();
            feed.data(msg.lastEventId, msg.data, receiving ? bytes => kitty.push(bytes,clipboard.offer) : undefined);
          } finally {
            receiving = false;
          }
          schedule();
        });
        events.addEventListener("resize", (event) => {
          if (run.disposed) return;
          try {
            feed.resize(JSON.parse((event as MessageEvent<string>).data));
            refs.lastSent = null;
            settleFit();
          } catch {
            return;
          }
          schedule();
        });
        events.addEventListener("exit", (event) => {
          if (run.disposed) return;
          run.exited = true;
          cancelReconnect();
          try {
            feed.exit(JSON.parse((event as MessageEvent<string>).data));
          } catch {
            /* keep closed state */
          }
          setStatus("closed");
          props.onExit?.();
          events.close();
          if (run.source === events) run.source = null;
          schedule();
        });
        events.addEventListener("access", () => {
          if (run.disposed) return;
          props.onStream?.("lost");
          setStatus((prev) => (prev === "closed" ? prev : "error"));
          setMessage("Access to this terminal was revoked.");
          dispose();
        });
        events.addEventListener("error", () => {
          if (run.disposed) return;
          props.onStream?.("lost");
          const closed =
            events.readyState === (globalThis.EventSource?.CLOSED ?? 2);
          if (closed) {
            setStatus((prev) => (prev === "closed" ? prev : "error"));
            setMessage("The terminal stream was refused.");
            dispose();
            return;
          }
          setStatus((prev) => (prev === "closed" ? prev : "reconnecting"));
          // It would also retry by itself, next to the one opened below.
          events.close();
          reconnectLater();
        });
      };
      const paused = () =>
        (refs.hidden && !refs.warm) || document.visibilityState === "hidden";
      const open = () => {
        // Shown meanwhile: the visit does not wait for that answer.
        if (run.sizing && refs.hidden) return;
        const size = refs.hidden && fits() ? paneGrid() : null;
        if (!size) {
          run.connect();
          return;
        }
        // Nobody sees the shell redraw now. Refused: drawn as it is.
        run.sizing = true;
        void sendResize(
          ptyId,
          size,
          props.documentNonce ?? "",
          props.session,
          true,
        )
          .catch(() => undefined)
          .then(() => {
            run.sizing = false;
            if (!run.disposed && !run.source && !run.exited && !paused() && run.reconnectTimer === null)
              run.connect();
          });
      };
      run.onVisibility = () => {
        if (run.disposed) return;
        if (paused()) {
          cancelReconnect();
          run.source?.close();
          run.source = null;
        } else if (!run.source && !run.exited) {
          cancelReconnect();
          open();
        }
      };
      document.addEventListener("visibilitychange", run.onVisibility);
      refs.syncStream = run.onVisibility;
      run.unsubscribeContext = subscribeRemoteContext(() => {
        if (!run.disposed) dispose();
      });
      // Asked for first: the renderer is built while the host answers.
      if (!paused()) open();
      run.renderer = new WebGlCellRenderer();
      run.renderer.configure(initial, schedule, failed);
      run.renderer.attach(hostEl);
      run.unsubDamage = run.model.subscribeDamage(schedule);
      schedule();
    } catch (error) {
      if (run.disposed) return;
      // `connect` assigned it, which the type checker does not see.
      (run.source as EventSource | null)?.close();
      run.source = null;
      refs.ended = true;
      setStatus("error");
      setMessage(error instanceof Error ? error.message : String(error));
    }
  })();
}

export function startFeed(
  pane: PaneState,
  hostEl: HTMLDivElement,
  ptyId: number,
  tap: (event: PointerEvent) => void,
): () => void {
  const stream = createStream(pane, hostEl, ptyId);
  openStream({ ...stream, ...createPaint(stream) }, tap);
  return () => {
    remoteViewers.delete(ptyId);
    stream.dispose();
  };
}
