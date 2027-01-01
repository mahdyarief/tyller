import type { PullStatus, ReminderStatus } from "@/core/bindings";
import { errorMessage } from "@/core/errorMessage";
import { createMemo, createSignal, onCleanup } from "solid-js";
import { newRequestId } from "./approveGroup";
import {
  activeWait,
  type Checks,
  type ChecksRequest,
  type CheckTask,
  canRead,
  openTask,
  type PullRow,
  pullRows,
  sendCheck,
  type WaitStatus,
} from "./taskChecks";
import { readLink } from "./taskLinkModel";

export type CheckProps = {
  tasks: readonly CheckTask[];
  seen: readonly PullStatus[];
  reminders: readonly ReminderStatus[];
  wake?: Checks;
  space?: string;
  context?: string;
  canAct: boolean;
  request: ChecksRequest;
  refresh: () => void;
};

type Action = Parameters<typeof sendCheck>[1];
type Start = Extract<Action, { kind: "waitTask" }>;
const now = () => Math.floor(Date.now() / 1000);
const key = (task: CheckTask, link?: string) =>
  JSON.stringify([task.id, task.revision, link]);

const waitKey = (w: WaitStatus) =>
  JSON.stringify([w.request, w.task, w.revision, w.trigger, w.link, w.due]);

function problem(error: unknown, fallback: string) {
  const code = errorMessage(error);
  if (code.includes("stale_context"))
    return "The task or access changed. Check the latest task.";
  if (code.includes("too_many_waits"))
    return "Cancel a wait in this Space before adding another.";
  if (code.includes("invalid_request"))
    return "Check the task and choose a new deadline.";
  if (code.includes("request_conflict"))
    return "This request changed. Check active waits.";
  return fallback;
}

/** One instance per Space activation. An uncertain retry keeps both the ID and the deadline. */
export function createCheckActions(props: CheckProps) {
  const rows = createMemo(() => pullRows(props.tasks, props.seen, props.wake));
  const waits = () => props.wake?.waits ?? [];
  const active = createMemo(() => waits().filter(activeWait));
  const finished = createMemo(() =>
    waits()
      .filter((w) => !activeWait(w))
      .sort((a, b) => (b.at ?? 0) - (a.at ?? 0)),
  );
  const [delay, setDelay] = createSignal(3600);
  // Solid batches signal writes. Claim synchronously, before a second click.
  const claimed = new Set<string>();
  const [pending, setPending] = createSignal<readonly string[]>([]);
  const [feedback, setFeedback] = createSignal<{
    text: string;
    success: boolean;
    visible: () => boolean;
  }>();
  const message = createMemo(() => {
    const item = feedback();
    return props.canAct && item?.visible() ? item : undefined;
  });
  const failure = () => !message()?.success && message()?.text;
  const notice = () => message()?.success && message()?.text;
  const attempts = new Map<string, Start>();
  let latest = 0;
  let disposed = false;
  onCleanup(() => {
    disposed = true;
  });
  const busy = (id: string) => pending().includes(id);
  const mayWait = () => props.canAct && props.wake?.canWait === true;
  const readable = (row: PullRow) => props.canAct && canRead(row, props.wake);
  const current = (item: CheckTask) =>
    props.tasks.some(
      (t) => t.id === item.id && t.revision === item.revision && openTask(t),
    );
  const reminded = (task: number) =>
    props.reminders.some((item) => item.task === task && !item.checkBack);
  const scheduled = (task: CheckTask, row?: PullRow) =>
    active().some((w) => {
      if (w.task !== task.id || w.revision !== task.revision) return false;
      if (!row) return w.trigger === "taskChanged";
      return (
        w.trigger === "pull" &&
        !!w.link &&
        !!task.links?.includes(w.link) &&
        readLink(w.link).number === row.number
      );
    });
  const reading = (row: PullRow) => busy(key(row.task, row.link));
  const cancelling = (w: WaitStatus) => busy(`cancel/${waitKey(w)}`);
  const changing = (task: CheckTask, row?: PullRow) =>
    busy(`wait/${key(task, row?.link)}`);
  const reminding = (task: CheckTask) => busy(`remind/${key(task)}`);
  const linked = (id: string) => rows().some((r) => key(r.task, r.link) === id);
  async function run(
    id: string,
    action: Action,
    visible: (success: boolean) => boolean,
    done: string,
    failed: string,
  ) {
    if (disposed || !props.canAct || claimed.has(id)) return;
    const serial = ++latest;
    claimed.add(id);
    setPending([...claimed]);
    setFeedback(undefined);
    const show = (success: boolean, text: string) => {
      if (disposed || !props.canAct || serial !== latest || !visible(success))
        return;
      setFeedback({ text, success, visible: () => visible(success) });
    };
    try {
      await sendCheck(props.request, action);
      show(true, done);
    } catch (e) {
      show(false, problem(e, failed));
    } finally {
      if (!disposed) {
        claimed.delete(id);
        setPending([...claimed]);
        props.refresh();
      }
    }
  }
  function read(row: PullRow) {
    if (!readable(row) || !rows().includes(row)) return;
    const id = key(row.task, row.link);
    void run(
      id,
      { kind: "readPull", task: row.task.id, link: row.link },
      () => linked(id) && readable(row),
      "",
      "GitHub could not be read. Try again.",
    );
  }
  function remind(row: PullRow) {
    if (!rows().includes(row) || !current(row.task) || reminded(row.task.id))
      return;
    const id = key(row.task, row.link);
    void run(
      `remind/${key(row.task)}`,
      {
        kind: "remind",
        task: row.task.id,
        revision: row.task.revision,
        due: now() + delay(),
        reason: `Pull request #${row.number}`,
      },
      () => linked(id) && current(row.task),
      "Reminder set.",
      "The reminder was not set. Try again.",
    );
  }
  function scheduleChange(selected: () => CheckTask | undefined) {
    const task = selected();
    if (task) schedule(task, undefined, selected);
  }
  function schedule(
    task: CheckTask,
    row?: PullRow,
    selected?: () => CheckTask | undefined,
  ) {
    if (
      disposed ||
      changing(task, row) ||
      !mayWait() ||
      !current(task) ||
      scheduled(task, row)
    )
      return;
    if (
      row &&
      (!row.local ||
        !readable(row) ||
        !rows().includes(row) ||
        key(row.task) !== key(task))
    )
      return;
    const id = key(task, row?.link);
    let action = attempts.get(id);
    if (
      !action ||
      action.due <= now() ||
      waits().some((w) => w.request === action?.request)
    ) {
      action = {
        kind: "waitTask",
        request: newRequestId(),
        task: task.id,
        revision: task.revision,
        due: now() + delay(),
        trigger: row ? "pull" : "taskChanged",
        ...(row && { link: row.link }),
      };
      attempts.set(id, action);
    }
    void run(
      `wait/${id}`,
      action,
      () =>
        mayWait() &&
        current(task) &&
        key(task, row?.link) === id &&
        (!selected || selected()?.id === task.id) &&
        (!row || (linked(id) && readable(row))),
      "Wait saved.",
      "Wait not confirmed. Check active waits before trying again.",
    );
  }
  function cancel(w: WaitStatus) {
    if (!mayWait() || !active().includes(w)) return;
    const id = waitKey(w);
    void run(
      `cancel/${id}`,
      { kind: "cancelWait", task: w.task, request: w.request },
      (success) =>
        mayWait() &&
        waits().some(
          (item) =>
            waitKey(item) === id &&
            (activeWait(item) || (success && item.state === "cancelled")),
        ),
      "Wait cancelled.",
      "Cancellation not confirmed. Check active waits.",
    );
  }
  return {
    rows,
    active,
    finished,
    delay,
    setDelay: (value: number) => {
      attempts.clear();
      setDelay(value);
    },
    mayWait,
    readable,
    reminded,
    scheduled,
    reading,
    cancelling,
    changing,
    reminding,
    scheduleChange,
    read,
    remind,
    schedule,
    cancel,
    failure,
    notice,
  };
}
export type CheckActions = ReturnType<typeof createCheckActions>;
