import { createMemo } from "solid-js";
import type { Attention } from "./board/boardRequests";
import { SuggestionList } from "./SuggestionList";
import { taskLiveRun, taskNewestRun } from "./TaskItemRow";
import { currentRunId } from "./TaskRowModel";
import {
  attentionOf,
  rankSuggestions,
  type SuggestionSource,
} from "./taskSuggestions";
import type { TaskItem, WorkerSession } from "./WorkerPanel";
import { REVIEW, waitingLabel } from "./waitingLabel";

/** What a dismissal of this reason is about; the board gets the same text from the host. */
function evidenceOf(
  session: WorkerSession,
  task: TaskItem,
  attention?: Attention,
) {
  const mine = (id: string) => task.runs?.includes(id);
  const current = currentRunId(
    task.runs,
    session.runs(),
    session.catalog()?.finished ?? [],
  );
  switch (attention) {
    case "question":
      return session
        .runs()
        .filter((run) => run.status === "question" && mine(run.runId))
        .map((run) => `${run.runId}:${run.questionRevision ?? run.revision}`)
        .sort()
        .join();
    case "approval":
      return session
        .catalog()
        ?.proposals?.filter((item) => item.member?.task === task.id)
        .map((item) => item.id)
        .sort()
        .join();
    case "stop":
      return session
        .catalog()
        ?.stops?.filter((item) => mine(item.runId))
        .map((item) => item.id)
        .sort()
        .join();
    case "review":
      return current;
  }
}

function sourceOf(session: WorkerSession, task: TaskItem): SuggestionSource {
  const run = taskNewestRun(task, session.runs());
  const live = taskLiveRun(task, session.runs());
  const current = currentRunId(
    task.runs,
    session.runs(),
    session.catalog()?.finished ?? [],
  );
  const ended = session
    .catalog()
    ?.finished?.find((item) => item.taskId === current);
  const attention = attentionOf(
    task,
    waitingLabel(task, run, ended?.state) === REVIEW,
  );
  return {
    space: session.scope.spaceId,
    task,
    attention,
    // A run in an unknown state may still work.
    active: (!!live && !live.complete) || run?.status === "unknown",
    evidence: evidenceOf(session, task, attention),
  };
}

/** What to look at next. It only opens a task; it never starts or changes one. */
export function TaskSuggestions(props: {
  visibleNeeds?: ReadonlySet<number>;
  session: WorkerSession;
  onOpen: (task: TaskItem) => void;
}) {
  // After a failed read the list may be old, or no longer allowed.
  const ranked = createMemo(() =>
    props.session.error()
      ? []
      : rankSuggestions(
          (props.session.catalog()?.tasks ?? []).map((task) =>
            sourceOf(props.session, task),
          ),
          Date.now(),
        ),
  );
  return (
    <SuggestionList
      ranked={ranked()}
      covered={(item) =>
        item.space === props.session.scope.spaceId &&
        !!props.visibleNeeds?.has(item.task.id)
      }
      onOpen={(item) => props.onOpen(item.task as TaskItem)}
    />
  );
}
