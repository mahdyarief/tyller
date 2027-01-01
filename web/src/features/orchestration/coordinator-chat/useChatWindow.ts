import type {
  ChatAccess_Serialize,
  ChatAction,
  ChatChanged,
  ChatPage_Serialize,
  ChatSnapshot_Serialize,
  WakeStatus_Serialize,
} from "@/core/bindings";
import { keyedTopic } from "@/core/keyedTopic";
import * as state from "@/core/state";
import { createEffect, createMemo, createSignal, onCleanup } from "solid-js";
import { showChat } from "../coordinatorTab";
import type { WorkerSession } from "../WorkerPanel";
import { latestActivity, watchChat } from "./Activity";
import type { ImageDraft } from "./attachments/draft";
import type { Scope } from "./attachments/transfer";
import { chatRequest } from "./chatRequest";
import { createdMaps } from "./createdMaps";
import { fetchWindow, mergeWindow } from "./delta";
import { prepend, rows } from "./history";
import { latestMessages } from "./JumpToLatest";
import { tasksForChat } from "./questionRows";
import { historySearch } from "./Search";

type Snapshot = ChatSnapshot_Serialize;
export function useChatWindow(
  props: {
    session?: WorkerSession;
    locating?: boolean;
    select: (id: string, automatic?: boolean) => void;
  },
  scope: Scope,
  remote: boolean,
  media: ImageDraft,
  setNotice: (text: string) => void,
) {
  const connection = state.useStateStreamToken();
  const topic = keyedTopic(
    () => scope.spaceId,
    (id) => state.useTopic(`chat:${id}`) as { value?: ChatChanged },
  );
  const [access, setAccess] = createSignal<ChatAccess_Serialize>();
  const [snapshot, setSnapshot] = createSignal<Snapshot>();
  function owner(task: number) {
    const chats = snapshot()?.chats;
    return chats?.tasks[String(task)] ?? chats?.fallback;
  }
  function belongs(task: number) {
    return owner(task) === snapshot()?.chats?.current;
  }
  // Checks and reminders list the whole Space even when a different chat is selected.
  function request(action: ChatAction) {
    switch (action.kind) {
      case "waitTask":
      case "cancelWait":
      case "readPull":
      case "remind":
        return chatRequest({ ...scope, chatId: owner(action.task) }, action);
      default:
        return chatRequest(scope, action);
    }
  }
  const [wake, setWake] = createSignal<WakeStatus_Serialize>();
  const [manager, setManager] = createSignal(false);
  const [history, setHistory] = createSignal<ChatPage_Serialize>({
    records: [],
    nextBefore: null,
  });
  const chatTasks = createMemo(() => tasksForChat(props.session, belongs));
  const entries = createMemo(() => rows(history().records, chatTasks));
  const [ready, setReady] = createSignal(false);
  const [failed, setFailed] = createSignal(false);
  const [paging, setPaging] = createSignal(false);
  const maps = createdMaps(
    () => props.session,
    () => !disposed && !!connection(),
  );
  let initial = true;
  let disposed = false;
  let fetching = false,
    again = false;
  let serial = 0;
  let cursor: string | undefined;
  let log: HTMLDivElement | undefined;
  const search = historySearch(request, () => log);
  let composer: HTMLTextAreaElement | undefined;
  const latest = latestMessages(
    () => log,
    search,
    () => composer,
  );
  const viewed = () => search.page() ?? history();
  const displayed = createMemo(() => {
    const list = search.page() ? rows(viewed().records, chatTasks) : entries();
    const cuts = snapshot()?.chats?.interruptions;
    if (!cuts) return list;
    const live = new Map(cuts.map(([turn, seq]) => [turn, seq]));
    return list.map((row) => {
      if (row.state !== "uncertain") return row;
      const seq = live.get(row.record.turn ?? "");
      return {
        ...row,
        previousFailure: !row.events.some((event) => event.seq === seq),
      };
    });
  });
  onCleanup(() => {
    disposed = true;
    serial++;
  });
  const active = () =>
    media.inContext() && !!connection() && ready() && !failed();
  createEffect(
    () =>
      active() ? { view: snapshot(), locating: props.locating } : undefined,
    (state) => {
      if (!state?.view) return;
      const { view, locating } = state;
      const seen = {
        ...(locating && { locating }),
        spaceId: scope.spaceId,
        activationEpoch: scope.activationEpoch,
        id: view.chats?.current ?? "base",
        revision: view.change.revision,
      };
      showChat(seen);
      return () =>
        showChat((previous) => (previous === seen ? undefined : previous));
    },
  );
  const change = () => topic()?.value;
  const progress = () => latestActivity(snapshot(), change());
  function refresh() {
    if (disposed || !connection()) return;
    if (fetching) {
      again = true;
      return;
    }
    void load();
  }
  async function load() {
    fetching = true;
    const id = ++serial;
    try {
      const result = await fetchWindow(request, snapshot(), cursor);
      if (id !== serial) return;
      const previous = snapshot();
      const next = result.snapshot;
      if (next.change.activationEpoch !== scope.activationEpoch) throw Error();
      if (scope.chatId && next.chats?.current !== scope.chatId) throw Error();
      if (
        next.chats &&
        !scope.chatId &&
        initial &&
        next.chats.home !== next.chats.current
      ) {
        props.select(next.chats.home, true);
        return;
      }
      initial = false;
      if (previous?.chats?.revision !== next.chats?.revision) search.close();
      const hint = change();
      const reset =
        !ready() ||
        previous?.change.generation !== next.change.generation ||
        (cursor && !result.delta);
      if (!reset && next.change.revision < (previous?.change.revision ?? 0))
        throw Error();
      if (
        again &&
        hint?.activationEpoch === scope.activationEpoch &&
        next.change.revision < hint.revision
      )
        return;
      cursor = result.cursor ?? undefined;
      latest.received(previous, next);
      setHistory((old) => (reset ? next.page : mergeWindow(old, next.page)));
      setAccess(result.access ?? undefined);
      setSnapshot(next);
      setWake(result.wake ?? undefined);
      setManager(result.policy_access === true);
      maps.received(next.page.records, previous?.change.revision);
      setReady(true);
      setFailed(false);
    } catch {
      if (id === serial && !again) {
        search.close();
        setFailed(true);
      }
    } finally {
      if (id === serial) {
        fetching = false;
        if (again) {
          again = false;
          refresh();
        }
      }
    }
  }
  createEffect(connection, () => {
    serial++;
    fetching = false;
    again = false;
    search.close();
    cursor = undefined;
    maps.clear();
    setReady(false);
    if (remote) {
      setSnapshot(undefined);
      setHistory({ records: [], nextBefore: null });
    }
    refresh();
  });
  watchChat(scope.activationEpoch, change, snapshot, refresh);
  // Space access can change without a chat record.
  createEffect(
    () =>
      [
        props.session?.catalog?.()?.mcp,
        props.session?.catalog?.()?.access,
      ] as const,
    ([mcp, mode], old) => {
      if (old && (mcp !== old[0] || mode !== old[1])) refresh();
    },
  );
  // A remote stream can miss the final change. Recheck only a stalled turn,
  // resetting the timer on streamed progress and stopping on disconnect.
  createEffect(
    () => active() && snapshot()?.activeTurn && snapshot()?.change.revision,
    (revision) => {
      if (typeof revision !== "number") return;
      const timer = setInterval(() => {
        if (!fetching) refresh();
      }, 5000);
      return () => clearInterval(timer);
    },
  );
  async function older() {
    const selected = search.page();
    const before = viewed().nextBefore;
    if (before === null || paging() || !active()) return;
    const token = connection();
    setPaging(true);
    setNotice("");
    try {
      const result = await chatRequest(scope, { kind: "page", before });
      if (
        selected !== search.page() ||
        disposed ||
        token !== connection() ||
        !active()
      )
        return;
      if (result.kind !== "page") throw Error();
      const height = log?.scrollHeight ?? 0;
      if (selected) search.select(prepend(selected, result.page, before));
      else setHistory((old) => prepend(old, result.page, before));
      queueMicrotask(() => {
        if (log) log.scrollTop += log.scrollHeight - height;
        latest.measure();
      });
    } catch {
      setNotice("Could not load earlier messages. Try again.");
    } finally {
      setPaging(false);
    }
  }

  return {
    chatTasks,
    belongs,
    request,
    connection,
    access,
    snapshot,
    history,
    entries,
    wake,
    manager,
    ready,
    failed,
    active,
    disposed: () => disposed,
    maps,
    progress,
    refresh,
    older,
    search,
    latest,
    displayed,
    paging,
    viewed,
    composer: () => composer,
    setComposer: (element: HTMLTextAreaElement) => {
      composer = element;
    },
    log: () => log,
    setLog: (element: HTMLDivElement) => {
      log = element;
    },
  };
}
