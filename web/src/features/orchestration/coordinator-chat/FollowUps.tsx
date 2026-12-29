import type { ChatAction, ChatReply_Serialize } from "@/core/bindings";
import { TaskPullRequest } from "../TaskPullRequest";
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
  return (
    <>
      <Reminders items={props.wake?.reminders ?? []} canCancel={props.canAct} request={props.request} refresh={props.refresh} />
      <TaskPullRequest tasks={props.session?.catalog?.()?.tasks ?? []} seen={props.wake?.pulls ?? []} reminders={props.wake?.reminders ?? []}
        canAct={props.canAct} request={props.request} refresh={props.refresh} />
      <RunningWorkers session={props.session} />
    </>
  );
}
