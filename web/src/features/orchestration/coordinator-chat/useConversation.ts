import type { ChatAction } from "@/core/bindings";
import { isRemoteWorkspace } from "@/core/remoteWorkspace";
import {
  createEffect,
  createMemo,
  createSignal,
  onCleanup,
  untrack,
} from "solid-js";
import type { CoordinatorChatProps } from "../CoordinatorChat";
import { maySend } from "../taskReviews";
import { intake } from "./attachments/intake";
import { acceptedTurn } from "./chatRequest";
import { isClear, localCommand } from "./commands";
import { rejectionReason } from "./draft";
import { createMemory } from "./Memory";
import { type NextStepActions, newestReply } from "./NextStep";
import { ownerQuestions } from "./OwnerQuestion";
import { pasteWarning } from "./PasteWarning";
import { answerReplies } from "./Reply";
import { recalledDraft } from "./recall";
import { useChatWindow } from "./useChatWindow";

type Send = Extract<ChatAction, { kind: "sendMessage" }>;
export function useConversation(
  props: CoordinatorChatProps & {
    chatId?: string;
    locating?: boolean;
    select: (id: string, automatic?: boolean) => void;
  },
) {
  const scope = untrack(() => ({
    spaceId: props.spaceId,
    activationEpoch: props.activationEpoch,
    chatId: props.chatId,
  }));
  const remote = isRemoteWorkspace();
  const [setup, setSetup] = createSignal(false);
  const [notice, setNotice] = createSignal("");
  const saved = recalledDraft(scope, remote);
  const { media, draft, edit: setDraft, submitted, rejected, accepted } = saved;
  onCleanup(media.mount());
  const { reviewing: retry, setRetry } = media;
  const [hold, setHold] = createSignal(false);
  const [working, setBusy] = createSignal(false);
  const busy = () => working() || media.sending();
  let pending = false;
  const view = useChatWindow(props, scope, remote, media, setNotice);
  const {
    request,
    access,
    snapshot,
    entries,
    wake,
    manager,
    active,
    disposed,
    latest,
    belongs,
    maps,
    refresh,
    search,
    displayed,
    composer,
    log,
    history,
  } = view;
  const replies = answerReplies(scope, remote, {
    log,
    rows: displayed,
    search,
    notify: setNotice,
    locked: () => busy() || retry(),
    focus: () => composer()?.focus(),
  });
  const generation = () => snapshot()?.change.generation;
  const writable = () => snapshot() && !snapshot()?.readOnly;
  const space = () => props.session?.props.name || "this Space";
  const canApprove = () =>
    !!(
      manager() &&
      writable() &&
      snapshot()?.canAssign &&
      access()?.rights.approve !== false
    );
  const canSend = () => maySend(snapshot(), access());
  const canStop = () =>
    writable() &&
    (access()?.rights.stop ?? true) &&
    snapshot()?.canStop === true &&
    snapshot()?.activeTurn;
  const warning = createMemo(() => pasteWarning(replies.message(draft()).text));
  const stale = () => media.stale(generation(), access()?.choiceRevision);
  const attached = () => media.items().length > 0;
  const intakeFiles = intake(
    media,
    remote,
    () => generation() ?? 0,
    () => !!(active() && canSend() && !busy() && !retry() && !disposed()),
  );
  const enabled = (text = draft()) =>
    active() &&
    !busy() &&
    canSend() &&
    (isClear(text)
      ? !attached()
      : !hold() &&
        (!access()?.pending ||
          access()?.pending?.agentId === access()?.active.agentId)) &&
    !stale() &&
    (!!text.trim() || attached()) &&
    (!attached() ||
      (access()?.choiceRevision != null &&
        (snapshot()?.imageSupport === "supported" ||
          snapshot()?.imageSupport === "unknown") &&
        media.items().every((i) => i.id))) &&
    !localCommand(text) &&
    !(text === draft() ? warning() : pasteWarning(text));
  const answered = createMemo(() =>
    entries()
      .filter((row) => row.answer && !row.worker)
      .at(-1),
  );
  const newest = createMemo(() => newestReply(entries()));
  const next: NextStepActions = {
    request,
    refresh,
    generation,
    choice: () => access()?.choiceRevision ?? undefined,
    tasks: () => props.session?.catalog?.()?.tasks,
    focus: () => composer()?.focus(),
    edit: (text) => {
      setDraft(draft().trim() ? `${draft()}\n\n${text}` : text);
      composer()?.focus();
    },
  };
  async function mutate(stop: boolean, text = draft()) {
    const current = snapshot();
    if (pending || !current || !active()) return;
    const generation = current.change.generation;
    let action: Send | Extract<ChatAction, { kind: "stop" }>;
    if (stop) {
      if (!canStop() || !current.activeTurn) return;
      action = { kind: "stop", turn: current.activeTurn, generation };
    } else {
      if (!enabled(text)) return;
      search.close();
      action = media.retry() ?? {
        kind: "sendMessage",
        choiceRevision: access()?.choiceRevision ?? undefined,
        ...replies.message(text),
        ...(attached() ? { images: media.items().map((i) => i.id ?? "") } : {}),
        generation,
      };
    }
    pending = true;
    setBusy(true);
    setNotice("");
    try {
      if (action.kind === "sendMessage") {
        submitted(action);
        latest.sent();
      }
      const result = await request(action);
      if (action.kind === "sendMessage") {
        const turn = acceptedTurn(action, result);
        if (turn) maps.sent(turn);
        accepted(
          isClear(action.text)
            ? { text: "" }
            : { ...action, text: replies.settle(action, true) },
        );
      } else if (result.kind !== "changed") throw Error();
    } catch (error) {
      if (action.kind === "sendMessage") {
        const reason =
          !retry() &&
          (rejectionReason(error) ??
            (isClear(action.text) && "Couldn’t start a new conversation."));
        if (reason) {
          rejected(replies.settle(action, false));
          setNotice(reason);
        } else setRetry(action);
      } else setNotice("Stop was not confirmed. Check the turn status.");
    } finally {
      media.setSending(false);
      pending = false;
      setBusy(false);
      refresh();
    }
  }
  const memory = createMemory({
    request,
    refresh,
    active,
    space,
    records: () => history().records,
    generation: () => generation() ?? 0,
    writable: () =>
      !!(active() && writable() && (access()?.rights.manage ?? !remote)),
  });
  const questionScope = {
    ...scope,
    get generation() {
      return generation();
    },
    get chatId() {
      return snapshot()?.chats?.current ?? scope.chatId;
    },
  };
  const questions = ownerQuestions(
    questionScope,
    () => props.session,
    displayed,
    log,
    () => !active() || !writable() || !snapshot()?.canAssign,
    belongs,
  );

  const around = () => ({
    session: props.session,
    wake: wake(),
    decided: questions.decided,
    canAct: active() && canSend(),
    canCheck: !!(active() && writable() && snapshot()?.canAssign),
    request,
    refresh,
    ready: snapshot(),
  });
  const phone = () => window.matchMedia?.("(max-width: 639px)")?.matches;
  createEffect(
    createMemo(
      () =>
        !props.locating &&
        canSend() &&
        snapshot()?.available &&
        (props.focused ?? 1),
    ),
    (focus) => {
      if (focus)
        queueMicrotask(() => composer()?.focus({ preventScroll: true }));
    },
  );
  const [resuming, setResuming] = createSignal(false);
  let continuing = false;
  const canEnd = () =>
    active() &&
    writable() &&
    snapshot()?.chats?.endGeneration === snapshot()?.change.generation &&
    access()?.rights.stop &&
    access()?.rights.manage &&
    access()?.rights.send;
  async function resume(turn: string, seq?: number) {
    const current = snapshot();
    const chats = current?.chats;
    if (
      !current ||
      !active() ||
      !(seq ? canEnd() : canSend()) ||
      continuing ||
      current.activeTurn ||
      chats?.interruptions?.every(
        ([id, n]) => id !== turn || (seq && n !== seq),
      ) ||
      chats?.items
        .find((item) => item.id === chats.current)
        ?.pending?.includes(turn)
    )
      return;
    continuing = true;
    setResuming(true);
    setNotice("");
    try {
      const generation = current.change.generation;
      if (seq) await request({ kind: "endReply", turn, seq, generation });
      else await request({ kind: "continueReply", turn, generation });
    } catch {
      setNotice(
        "Check the interrupted reply and your access before trying again.",
      );
    } finally {
      continuing = false;
      setResuming(false);
      refresh();
    }
  }
  return {
    scope,
    remote,
    setup,
    setSetup,
    notice,
    setNotice,
    saved,
    retry,
    hold,
    setHold,
    busy,
    view,
    replies,
    generation,
    writable,
    canApprove,
    canSend,
    canStop,
    warning,
    stale,
    attached,
    intakeFiles,
    enabled,
    answered,
    newest,
    next,
    mutate,
    memory,
    questions,
    around,
    phone,
    canEnd,
    resume,
    resuming,
  };
}
