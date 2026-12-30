import type {
  TaskActivity_Serialize as Activity,
  TaskEntry_Serialize as Entry,
  TaskMessageSource as MessageSource,
} from "@/core/bindings";
import { Button } from "@/ui/button";
import {
  createEffect,
  createMemo,
  createSignal,
  For,
  onCleanup,
  Show,
} from "solid-js";
import { ClampedText } from "./ClampedText";
import { ChatProse } from "./coordinator-chat/ChatMarkdown";
import { chatRequest } from "./coordinator-chat/chatRequest";
import TaskComposer, {
  type TaskMessage,
} from "./coordinator-chat/TaskComposer";
import { TaskEvidenceMessage } from "./coordinator-chat/TaskEvidenceMessage";
import { LinkChip } from "./LinkChip";
import { formatTaskTime } from "./TaskRowModel";
import { statusLabel } from "./TaskStatus";
import { readLink } from "./taskLinks";
import type { WorkerSession } from "./WorkerPanel";
import type { TaskItem } from "./workerSessionModel";

function commentSender(scope: WorkerSession["scope"], task: number) {
  const destination = { ...scope };
  return async (message: TaskMessage) => {
    const reply = await chatRequest(destination, {
      kind: "commentTask",
      task,
      ...message,
    });
    if (
      reply.kind !== "accepted" ||
      reply.request !== `comment/${task}/${message.request}`
    )
      throw Error();
  };
}

/** Why a comment has no reply under it. */
const OPEN: Record<string, string> = {
  failed: "The Coordinator could not reply. See the chat.",
  stopped: "The reply was stopped.",
  interrupted: "The reply was interrupted. See the chat.",
};

/** How many entries an open task shows at first. */
const NEWEST = 10;
const WHO = { agent: "Coordinator", person: "You", tyller: "Tyller" };
const REPORTS: Record<string, string> = {
  done: "reported done",
  failed: "reported a failure",
  question: "asked a question",
};

/** Who did what, in one line. */
export function entryLine(entry: Entry): [who: string, what: string] {
  const who = WHO[entry.by];
  const worker = entry.worker ?? "A worker";
  switch (entry.kind) {
    case "created":
      return [who, "added this task"];
    // A note that names a worker is what that worker was told.
    case "note":
      return [
        who,
        entry.worker ? `wrote to ${entry.worker}` : "updated the note",
      ];
    case "criteria":
      return [
        who,
        entry.text ? "set what done means" : "removed what done means",
      ];
    case "worker":
      return [
        worker,
        entry.outcome === "failed" ? "could not start" : "started",
      ];
    case "report":
      return [worker, REPORTS[entry.outcome ?? ""] ?? "reported"];
    case "question":
      return [who, "asked you"];
    case "answer":
      return [who, entry.outcome ? "asked for changes" : "answered"];
    case "comment":
      return [who, "commented"];
    case "reply":
      return [who, "replied"];
    case "links":
      return [who, "added links"];
    case "status": {
      if (entry.outcome === "checked")
        return [who, "checked the result and closed it"];
      if (entry.outcome === "accepted")
        return [who, "accepted the result and closed it"];
      return [who, `moved it to ${statusLabel(entry.status ?? "planned")}`];
    }
  }
}

/** Match QuestionRow::line exactly so a later decision cannot rewrite history. */
function displayText(entry: Entry, task: TaskItem) {
  if (entry.kind !== "answer" || entry.by !== "person" || entry.outcome)
    return entry.text;
  // Rust debug strings escape e.g. combining marks and emoji joiners.
  // Skip escaped backslashes so a literal Unicode escape stays literal.
  const line = entry.text?.replace(/\\\\|\\u\{([a-f0-9]{1,6})\}/g, (s, hex) => {
    const code = Number.parseInt(hex, 16);
    return code > 127 && code <= 0x10ffff ? String.fromCodePoint(code) : s;
  });
  for (const { id, question, answer } of task.decision?.questions ?? []) {
    if (!answer) continue;
    const value = answer.text
      ? JSON.stringify(answer.text)
      : `[${answer.selected.map((s) => JSON.stringify(s)).join(", ")}]`;
    if (line === `[${id}] ${JSON.stringify(question)} ${value}`)
      return `${question}\n${answer.text ?? `• ${answer.selected.join("\n• ")}`}`;
  }
  return entry.text;
}

function Row(props: {
  entry: Entry;
  scope: WorkerSession["scope"];
  task: TaskItem;
  source?: MessageSource;
  now: number /** The entry before says the same. */;
  repeats: boolean;
}) {
  const line = () => entryLine(props.entry);
  return (
    <li data-entry={props.entry.kind} class="task-entry min-w-0">
      <p class="flex min-w-0 items-baseline gap-1.5">
        <span class="min-w-0 flex-1 [overflow-wrap:anywhere]">
          <strong class="font-medium text-koma-fg">{line()[0]}</strong>{" "}
          {line()[1]}
        </span>
        <time
          class="shrink-0 text-[11px] tabular-nums"
          title={new Date(props.entry.at).toLocaleString()}
        >
          {formatTaskTime(props.entry.at, props.now, false)}
        </time>
      </p>
      <Show when={!props.repeats && displayText(props.entry, props.task)}>
        {(text) => (
          <Show
            when={props.entry.kind === "links"}
            fallback={
              <Show
                when={props.entry.kind === "reply"}
                fallback={<ClampedText class="text-koma-fg/80" text={text()} />}
              >
                <div class="max-h-48 overflow-y-auto text-koma-fg/80">
                  <ChatProse text={text()} />
                </div>
              </Show>
            }
          >
            <p class="flex flex-wrap gap-1 pt-0.5">
              <For each={text().split("\n")}>
                {(link) => <LinkChip link={readLink(link)} />}
              </For>
            </p>
          </Show>
        )}
      </Show>
      <Show when={props.entry.images}>
        <TaskEvidenceMessage
          scope={props.scope}
          task={props.task.id}
          entry={props.entry}
          source={props.source}
        />
      </Show>
      <Show
        when={
          props.entry.kind === "comment" && props.entry.outcome !== "answered"
        }
      >
        <p role="status">
          {OPEN[props.entry.outcome ?? ""] ?? "Waiting for the Coordinator…"}
        </p>
      </Show>
    </li>
  );
}

/** What happened to a task. Read when the task is opened, the newest at the end. */
export default function TaskActivity(props: {
  task: TaskItem;
  session: WorkerSession;
  /** Whether this person may comment. */
  comment?: boolean;
  /** Shows that field, and moves the focus there each time it changes. */
  focus?: number;
  now?: number | (() => number);
}) {
  const [activity, setActivity] = createSignal<Activity>();
  const [failed, setFailed] = createSignal(false);
  const [all, setAll] = createSignal(false);
  let serial = 0;
  async function load(task = props.task.id, scope = props.session.scope) {
    const id = ++serial;
    try {
      const reply = await chatRequest(scope, {
        kind: "taskActivity",
        task,
      });
      if (id !== serial) return;
      if (reply.kind !== "activity" || reply.activity.task !== task)
        throw Error();
      setActivity(reply.activity);
      setFailed(false);
    } catch {
      if (id === serial) setFailed(true);
    }
  }
  // One value, so that other changes of the task read nothing.
  const target = createMemo(() => {
    const { spaceId, activationEpoch } = props.session.scope;
    return JSON.stringify([
      spaceId,
      activationEpoch,
      props.task.id,
      props.task.createdAt,
    ]);
  });
  createEffect(
    createMemo(
      () => ({
        key: target(),
        task: props.task.id,
        version: props.task.activity,
        scope: props.session.scope,
      }),
      { equals: (a, b) => a.key === b.key && a.version === b.version },
    ),
    ({ key, task, scope }, previous) => {
      if (previous?.key !== key) {
        setActivity(undefined);
        setAll(false);
        setFailed(false);
      }
      void load(task, scope);
    },
  );
  onCleanup(() => {
    serial++;
  });
  const now = () =>
    (typeof props.now === "function" ? props.now() : props.now) ?? Date.now();
  const entries = () => activity()?.entries ?? [];
  // A change of the state carries the note along.
  const repeats = (entry: Entry) =>
    entry.kind === "status" &&
    !!entry.text &&
    entries()
      .filter((other) => other.id < entry.id && other.text)
      .at(-1)?.text === entry.text;
  const hidden = () => (all() ? 0 : Math.max(0, entries().length - NEWEST));
  return (
    <section aria-label="Activity" class="min-w-0 text-xs text-koma-dim">
      <Show when={entries().length > NEWEST}>
        <Button
          size="xs"
          variant="ghost"
          class="-ml-2"
          aria-expanded={all() ? "true" : "false"}
          onClick={() => setAll(!all())}
        >
          {all() ? "Show less" : `Show ${hidden()} earlier`}
        </Button>
      </Show>
      <Show when={activity()?.earlier && !hidden()}>
        <p>
          {entries().length
            ? "Earlier activity was not kept."
            : "No activity was recorded yet."}
        </p>
      </Show>
      <ol class="task-activity">
        <For each={entries().slice(hidden())} keyed={(entry) => entry.id}>
          {(entry) => (
            <Row
              entry={entry()}
              task={props.task}
              scope={props.session.scope}
              source={activity()?.sources?.find((s) => s.entry === entry().id)}
              now={now()}
              repeats={repeats(entry())}
            />
          )}
        </For>
      </ol>
      <Show when={failed()}>
        <p role="alert">
          Could not load the activity.{" "}
          <Button
            size="xs"
            variant="link"
            class="px-0"
            onClick={() => void load()}
          >
            Try again
          </Button>
        </p>
      </Show>
      <Show when={props.comment && props.focus}>
        <div class="max-w-md pt-2">
          <TaskComposer
            scope={props.session.scope}
            about={`comment/${props.task.id}`}
            label={`Comment on ${props.task.title}`}
            placeholder="Comment…"
            place={props.session.props.rules}
            limit={6144}
            focus={props.focus}
            refused={(e) =>
              String(e).includes("task_closed")
                ? "This task is closed. Reopen it to comment."
                : undefined
            }
            version={props.task.revision}
            createdAt={props.task.createdAt}
            send={commentSender(props.session.scope, props.task.id)}
          />
        </div>
      </Show>
    </section>
  );
}
