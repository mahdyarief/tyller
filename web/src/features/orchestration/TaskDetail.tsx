import { Button } from "@/ui/button";
import { Disclosure } from "@/ui/disclosure";
import { createEffect, createSignal, For, Show } from "solid-js";
import { AttemptOutput, EarlierAttempts } from "./AttemptContext";
import { approvalPlan, waiting } from "./coordinator-chat/OwnerQuestion";
import TaskActivity from "./TaskActivity";
import { PlanFold } from "./TaskFlow";
import { TaskParts } from "./TaskParts";
import { formatTaskTime } from "./TaskRowModel";
import type { createTaskItemRow } from "./taskItemRowState";
import WorkerHandoff from "./WorkerHandoff";
import type { TaskItem } from "./WorkerPanel";

type Row = { row: ReturnType<typeof createTaskItemRow> };
const plural = (count: number, word: string) =>
  `${count} ${word}${count === 1 ? "" : "s"}`;

/** What came out of the task: the newest report and its file. */
export function TaskResult(props: Row) {
  const { task, result, session, now } = props.row;
  const output = () => (
    <Show when={result()}>
      {(shown) => (
        <div class="flex min-w-0 flex-col gap-1 text-koma-fg">
          <AttemptOutput
            session={session}
            item={shown().item}
            report={shown().report}
          />
        </div>
      )}
    </Show>
  );
  return (
    <Show when={result()}>
      {(shown) => (
        <section
          aria-label={shown().label}
          class="flex min-w-0 flex-col gap-1 pt-1"
        >
          {/* Behind a closing summary the last report is a detail. */}
          <Show
            when={!task().summary}
            fallback={
              <Disclosure class="text-koma-dim" summary={shown().label}>
                <div class="pl-5">{output()}</div>
              </Disclosure>
            }
          >
            <h4 class="flex items-baseline gap-2 text-[11px] text-koma-dim">
              <span class="flex-1 font-semibold">{shown().label}</span>
              <Show when={shown().at}>
                {(at) => <time>{formatTaskTime(at(), now(), false)}</time>}
              </Show>
            </h4>
            {output()}
          </Show>
        </section>
      )}
    </Show>
  );
}

/** Everything else of an open task. Each part opens in its place. */
export function TaskFolds(
  props: Row & { openTask?: (task: TaskItem) => void },
) {
  const {
    task,
    session,
    now,
    newest,
    result,
    earlier,
    commenting,
    canComment,
    comment,
  } = props.row;
  const [activity, setActivity] = createSignal(false);
  createEffect(commenting, (asked) => {
    if (asked) setActivity(true);
  });
  const planInQuestion = () => waiting(task()) && !!approvalPlan(task());
  const messages = () => newest()?.messages?.length ?? 0;
  const events = () => task().activity ?? 0;
  const answers = () =>
    task().decision?.questions?.filter((q) => q.answer) ?? [];
  return (
    <div class="mt-1 flex min-w-0 flex-col gap-0! border-t border-koma-border pt-1 text-koma-dim empty:hidden">
      {/* A plan that waits for approval stands in its question. */}
      <Show when={!planInQuestion()}>
        <PlanFold task={task()} open={!newest() && !task().summary} />
      </Show>
      <Show when={answers().length}>
        <Disclosure summary={plural(answers().length, "saved answer")}>
          <dl class="grid min-w-0 gap-1 pl-5 wrap-anywhere">
            <For each={answers()}>
              {(q) => (
                <div>
                  <dt>{q.question}</dt>
                  <dd class="font-semibold text-koma-fg">
                    {q.answer?.text ?? q.answer?.selected.join(", ")}
                  </dd>
                </div>
              )}
            </For>
          </dl>
        </Disclosure>
      </Show>
      <TaskParts session={session} task={task()} open={props.openTask} />
      <Show when={!planInQuestion() && task().doneMeans}>
        {(text) => (
          <Disclosure
            class="task-fold"
            open={!newest() && !result()}
            summary="Done means"
          >
            <p class="min-w-0 pl-5 text-koma-fg/80 [overflow-wrap:anywhere]">
              {text()}
            </p>
          </Disclosure>
        )}
      </Show>
      <EarlierAttempts session={session} items={earlier()} now={now()} />
      <Show when={messages() ? newest() : undefined}>
        {(run) => (
          <Disclosure summary={plural(messages(), "message")}>
            <div class="pl-5">
              <WorkerHandoff
                scope={session.scope}
                run={{ ...run(), artifact: undefined }}
                disabled={session.busy()}
                send={session.send}
                onOpen={session.onOpenFile}
              />
            </div>
          </Disclosure>
        )}
      </Show>
      <Show when={events() > 1 || commenting()}>
        <div class="relative">
          <Disclosure
            class="task-fold"
            open={activity()}
            onToggle={(event) => setActivity(event.currentTarget.open)}
            summary={plural(events(), "event")}
          >
            <Show when={activity()}>
              <div class="pl-5">
                <TaskActivity
                  task={task()}
                  session={session}
                  now={now()}
                  comment={canComment()}
                  focus={commenting()}
                />
              </div>
            </Show>
          </Disclosure>
          <Show when={canComment() && !commenting()}>
            {/* As high as the label's row, so both share one center line. */}
            <div class="absolute top-0 right-0 flex h-7 items-center max-sm:h-11 pointer-coarse:h-11">
              <Button size="xs" variant="ghost" onClick={comment}>
                Comment
              </Button>
            </div>
          </Show>
        </div>
      </Show>
    </div>
  );
}
