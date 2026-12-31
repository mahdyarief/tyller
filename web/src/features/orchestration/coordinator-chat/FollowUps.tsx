import type {
  ChatAction,
  ChatReply_Serialize,
  ChatSnapshot_Serialize,
} from "@/core/bindings";
import { Show } from "solid-js";
import { TaskPullRequest } from "../TaskPullRequest";
import { TaskWait } from "../TaskWait";
import type { WorkerSession } from "../WorkerPanel";
import { Reminders } from "./Reminders";
import { RunningWorkers } from "./RunningWorkers";
import { WorkSummary } from "./WorkSummary";

type Wake = NonNullable<Extract<ChatReply_Serialize, { kind: "snapshot" }>["wake"]>;

type Around = {
  session?: WorkerSession;
  wake?: Wake;
  decided?: (task: number) => boolean;
  canAct: boolean;
  request: (action: ChatAction) => Promise<ChatReply_Serialize>;
  refresh: () => void;
};

const tasks = (props: Around) => props.session?.catalog?.()?.tasks ?? [];
// A canceled task drops its reminder only at the due time.
const reminders = (props: Around) => (props.wake?.reminders ?? []).filter((item) =>
  // A check for later stays in the list of waiting tasks, and one of the Coordinator asks nothing of the owner.
  (!item.checkBack || (item.told && !item.byCoordinator)) && !tasks(props).some((task) => task.id === item.task && (task.status === "done" || task.status === "canceled")));

/** What Tyller promised to remind the owner of. */
export function FollowUps(props: Around) {
  return (
    <>
      <WorkSummary
        session={props.session}
        wake={props.wake}
        decided={props.decided}
      />
      <Reminders
        items={reminders(props)}
        canCancel={props.canAct}
        request={props.request}
        refresh={props.refresh}
      />
    </>
  );
}

/** The Space and its open work share a row in narrow panels. */
export function ChatTitle(
  props: Around & { ready?: ChatSnapshot_Serialize; canCheck: boolean },
) {
  return (
    <div class="chat-title">
      <strong class="min-w-0 max-w-64 truncate" title={props.session?.props.name}>
        {props.session?.props.name || "Coordinator"}
      </strong>
      <Show when={props.ready}>
        <div class="flex min-w-0 gap-3 empty:hidden">
          <TaskWait session={props.session} wake={props.wake} />
          <TaskPullRequest
            tasks={tasks(props)}
            seen={props.wake?.pulls ?? []}
            reminders={reminders(props)}
            wake={props.wake}
            context={JSON.stringify([
              props.session?.key,
              props.ready?.change.generation,
            ])}
            space={props.session?.props.name}
            canAct={
              props.canAct ||
              (props.canCheck &&
                !!(props.wake?.canWait || props.wake?.canReadPull))
            }
            request={props.request}
            refresh={props.refresh}
          />
          <RunningWorkers session={props.session} />
        </div>
      </Show>
    </div>
  );
}
