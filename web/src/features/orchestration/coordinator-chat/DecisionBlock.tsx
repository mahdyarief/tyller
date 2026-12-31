import { Button } from "@/ui/button";
import { Icon } from "@/ui/icon";
import { ArrowRight02Icon } from "@hugeicons/core-free-icons";
import { Show } from "solid-js";
import type { TaskItem } from "../workerSessionModel";
import { DecisionHead } from "./QuestionGroup";
import { askedAt, optionCounts } from "./questionRows";

/** One open question of a chat, with the action that opens it. */
export function DecisionBlock(props: {
  task: TaskItem;
  open: (task: number) => void;
  /** What the plan under approval is for. */
  goal?: string;
  /** When the chat recorded the question. */
  recorded?: number;
}) {
  return (
    <div
      data-owner-question={props.task.id}
      role="group"
      aria-label="Needs you"
      class="owner-question decision-block"
    >
      <DecisionHead
        task={props.task}
        open={props.open}
        asked={askedAt(props.task, props.recorded)}
      />
      <strong>{props.task.decision?.question}</strong>
      <Show when={props.goal}>
        {(goal) => <p class="text-koma-dim">{goal()}</p>}
      </Show>
      <Show when={optionCounts(props.task)}>
        {(counts) => (
          <p class="decision-counts text-xs text-koma-dim">{counts()}</p>
        )}
      </Show>
      <Button size="sm" onClick={() => props.open(props.task.id)}>
        Review decision
        <Icon icon={ArrowRight02Icon} strokeWidth={2} data-icon="inline-end" />
      </Button>
    </div>
  );
}
