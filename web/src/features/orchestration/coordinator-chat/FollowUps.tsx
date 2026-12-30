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
      <WorkSummary session={props.session} wake={props.wake} />
      <Reminders
        items={reminders(props)}
        canCancel={props.canAct}
        request={props.request}
        refresh={props.refresh}
      />
    </>
  );
}

/** The Space, and on a line of its own what is still open: waiting tasks, pull requests and running workers. */
export function ChatTitle(
  props: Around & { ready?: ChatSnapshot_Serialize; canCheck: boolean },
) {
  return (
    <>
      <strong class="min-w-0 grow basis-0 truncate">{props.session?.props.name || "Coordinator"}</strong>
      <Show when={props.ready}>
        <div class="relative z-1 order-last -mt-1 pointer-coarse:mt-1 flex min-w-0 basis-full gap-4 empty:hidden">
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
    </>
  );
}
