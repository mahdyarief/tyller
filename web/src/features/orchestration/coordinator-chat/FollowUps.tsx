import type { ChatAction, ChatReply_Serialize } from "@/core/bindings";
import { Show } from "solid-js";
import { TaskPullRequest } from "../TaskPullRequest";
import { TaskWait } from "../TaskWait";
import type { WorkerSession } from "../WorkerPanel";
import { Reminders } from "./Reminders";
import { RunningWorkers } from "./RunningWorkers";

type Wake = NonNullable<Extract<ChatReply_Serialize, { kind: "snapshot" }>["wake"]>;

/** What is still open around the chat: promises, pull requests and running workers. */
export function FollowUps(props: {
  session?: WorkerSession;
  wake?: Wake;
  canAct: boolean;
  request: (action: ChatAction) => Promise<ChatReply_Serialize>;
  refresh: () => void;
}) {
  const tasks = () => props.session?.catalog?.()?.tasks ?? [];
  // A canceled task drops its reminder only at the due time.
  const reminders = () => (props.wake?.reminders ?? []).filter((item) =>
    // A hint for later stays in the list of waiting tasks until it is told.
    (!item.checkBack || item.told) && !tasks().some((task) => task.id === item.task && (task.status === "done" || task.status === "canceled")));
  return (
    <>
      <Reminders items={reminders()} canCancel={props.canAct} request={props.request} refresh={props.refresh} />
      <TaskPullRequest tasks={tasks()} seen={props.wake?.pulls ?? []} reminders={reminders()}
        canAct={props.canAct} request={props.request} refresh={props.refresh} />
      <RunningWorkers session={props.session} />
    </>
  );
}

/** The Space, and under it how many of its tasks wait. */
export function ChatTitle(props: { session?: WorkerSession; wake?: Wake; ready: boolean }) {
  return (
    <div class="min-w-0 flex-1">
      <strong class="block truncate">{props.session?.props.name || "Coordinator"}</strong>
      <Show when={props.ready}><TaskWait session={props.session} wake={props.wake} /></Show>
    </div>
  );
}
