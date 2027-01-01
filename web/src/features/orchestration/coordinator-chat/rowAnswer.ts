import { isRemoteWorkspace } from "@/core/remoteWorkspace";
import { createSignal, onCleanup, untrack } from "solid-js";
import type { TaskItem } from "../workerSessionModel";
import { chatRequest } from "./chatRequest";
import { privateInput, rejectionReason } from "./draft";
import { drafts, taskDraft } from "./draftStorage";
import {
  type QuestionRow,
  questionsLeft,
  rowKey,
  type Selection,
} from "./questionRows";
import { delivery } from "./taskDelivery";
export type GroupProps = {
  task: TaskItem;
  scope: Parameters<typeof chatRequest>[0] & { generation?: number };
  disabled?: boolean;
  inline?: boolean;
  open?: (task: number) => void;
};

export function groupKey({ scope, task }: GroupProps) {
  return JSON.stringify([
    scope.spaceId,
    scope.activationEpoch,
    scope.chatId,
    scope.generation,
    task.id,
    task.createdAt,
  ]);
}

type Draft = {
  generation?: number;
  selected: string[];
  text: string;
  other: boolean;
};
export function readPart(raw: string): Draft | undefined {
  if (!raw || privateInput.test(raw)) return;
  try {
    const data = JSON.parse(raw);
    if (
      typeof data?.other === "boolean" &&
      (data.generation === undefined ||
        Number.isSafeInteger(data.generation)) &&
      typeof data.text === "string" &&
      Array.isArray(data.selected) &&
      data.selected.every((v: unknown) => typeof v === "string")
    )
      return data;
  } catch {
    // Never send a damaged draft.
  }
}

export function createRowAnswer(props: GroupProps, row: QuestionRow) {
  const { scope, task } = untrack(() => ({
    scope: { ...props.scope },
    task: props.task,
  }));
  const target = groupKey({ scope, task });
  const key = rowKey(row);
  const about = taskDraft(`answer/${task.id}/${key}`, task.createdAt);
  const transaction = delivery(scope, about);
  const slot = drafts(isRemoteWorkspace()).slot(scope, about);
  const restored = readPart(slot.initial);
  const generation = scope.generation ?? restored?.generation;
  const stale =
    restored?.generation != null && restored.generation !== generation;
  const [earlier, showEarlier] = createSignal(stale ? restored : undefined);
  const [draft, setDraft] = createSignal<Draft>(
    (!stale && restored) || {
      selected: [],
      text: "",
      other: !row.choices.length,
    },
  );
  const [error, fail] = createSignal("");
  const [sent, accept] = createSignal(false);
  let alive = true;
  onCleanup(() => {
    alive = false;
  });
  const current = () =>
    alive &&
    transaction.current() &&
    groupKey(props) === target &&
    props.task.status === "needs_you" &&
    !props.task.decision?.answer &&
    questionsLeft(props.task).some((q) => rowKey(q) === key);
  const disabled = () =>
    props.disabled || transaction.busy() || sent() || !!earlier();
  const tooLong = () =>
    draft().other && new TextEncoder().encode(draft().text).length > 2048;
  const ready = () => {
    const d = draft();
    if (d.other) return row.allowText && !!d.text.trim() && !tooLong();
    return (
      d.selected.length > 0 &&
      (row.multiple || d.selected.length === 1) &&
      d.selected.every((s) => row.choices.includes(s))
    );
  };
  function edit(next: Draft) {
    if (!current() || disabled() || transaction.locked()) return;
    fail("");
    setDraft(next);
    const raw = JSON.stringify({ ...next, generation });
    const safe =
      !privateInput.test(next.text) &&
      !privateInput.test(raw) &&
      !next.text.includes("\0") &&
      raw.length <= 8192;
    slot.save(safe && (next.text || next.selected.length) ? raw : "");
  }
  function toggle(choice: string) {
    const d = draft();
    const selected = d.other ? [] : d.selected;
    const add = row.multiple ? [...selected, choice] : [choice];
    const next = selected.includes(choice)
      ? selected.filter((s) => s !== choice)
      : add;
    edit({ ...d, selected: next, other: false });
  }
  async function send() {
    if (!current() || disabled() || !ready() || !transaction.begin()) return;
    const { text, selected, other } = draft();
    const answer: Selection = other
      ? { selected: [], text: text.trim() }
      : { selected };
    const expected = `answer/${task.id}/${props.task.decision?.revision}`;
    const action = {
      kind: "answerTask" as const,
      task: task.id,
      revision: props.task.revision,
      text: "",
      close: false,
      part: {
        id: row.id,
        revision: row.revision,
        ...(generation != null && { generation }),
        ...answer,
      },
    };
    fail("");
    try {
      const result = await chatRequest(scope, action);
      if (
        result.kind !== "changed" &&
        (result.kind !== "accepted" || result.request !== expected)
      )
        throw Error();
      slot.remove();
      if (current()) accept(true);
    } catch (e) {
      if (!current()) return;
      const reason = rejectionReason(e);
      if (/memory_secret/.test(String(e))) slot.remove();
      if (/changed|already answered|stale_context/.test(String(e))) {
        fail("Question changed or already answered. Check Tasks.");
        return;
      }
      if (/invalid_request|unknown field|invalid params/.test(String(e))) {
        fail("Update Tyller and reopen the task to answer these questions.");
        return;
      }
      fail(reason ?? "Delivery uncertain. Check Tasks before sending again.");
    } finally {
      transaction.end();
    }
  }
  return {
    draft,
    earlier,
    discard() {
      if (!current() || transaction.locked() || !earlier()) return;
      slot.remove();
      showEarlier(undefined);
    },
    disabled,
    ready,
    tooLong,
    error,
    sent,
    send,
    toggle,
    busy: transaction.busy,
    other: () => edit({ ...draft(), other: true }),
    write: (text: string) => edit({ ...draft(), other: true, text }),
  };
}
