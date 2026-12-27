import type { SpaceView_Serialize } from "@/core/commands";
import { useTopic } from "@/core/state";
import { isCoordinator } from "./coordinatorTab";
import { Button } from "@/ui/button";
import { createEffect, createSignal, Show } from "solid-js";
import { errorText } from "./approveGroup";
import ApprovalBar from "./ApprovalBar";
import CoordinatorPage from "./CoordinatorPage";
import type { StopRequest } from "./StopRequests";
import TasksPage from "./TasksPage";
import SessionsPage from "./SessionsPage";
import { sessionKey, bars } from "./workerSessionModel";
import type { WorkerPanelProps } from "./workerSessionModel";
import { createSession } from "./workerSession";

export type { StopRequest };

export default function WorkerPanel(props: WorkerPanelProps) {
  // A different workspace or activation invalidates the entire approval, including late replies.
  return (
    <Show keyed when={sessionKey(props)}>
      {(_key: string) => <Panel {...props} />}
    </Show>
  );
}

function OpenCoordinator(props: WorkerPanelProps) {
  const space = useTopic(`space:${props.spaceId}`) as { value?: SpaceView_Serialize };
  const active = () => {
    const view = space.value;
    return view?.tabs.some((tab) => tab.id === view.activeTabId && isCoordinator(tab));
  };
  return (
    <Show when={!active()}>
      <Button variant="outline" onClick={() => props.openChat?.()}>Open Coordinator</Button>
    </Show>
  );
}

function Panel(props: WorkerPanelProps) {
  const session = createSession(props);
  const [showSessions, setShowSessions] = createSignal(false);
  createEffect(() => props.openRun, (run) => {
    if (run) setShowSessions(false);
  });
  const start = (provider: string, command: string) => {
    if (props.start) return props.start(provider, command);
    return session.startCoordinator(provider, command);
  };
  const adopt = (tabId: number, pane: number) => {
    if (props.adopt) return props.adopt(tabId, pane);
    return session.adopt(pane);
  };
  if (props.chat) return (
    <CoordinatorPage session={session} start={start} adopt={adopt}
      chat focused={props.focused} toggleTasks={props.toggleTasks} />
  );
  return (
    <aside
      aria-label="Tasks"
      class="flex h-full w-full max-w-full min-w-0 flex-col gap-3 overflow-x-hidden overflow-y-auto border-l border-koma-border bg-koma-panel p-3 text-xs text-koma-fg"
    >
      <header class="flex min-w-0 items-center gap-2">
        <strong
          class="min-w-0 flex-1 truncate"
          title={`Tasks · ${props.name}`}
        >
          Tasks · {props.name}
        </strong>
        <Button size="sm" variant="ghost" onClick={props.close}>
          Close
        </Button>
      </header>
      <nav aria-label="Tasks and sessions" class="flex gap-1">
        <Button
          size="sm"
          variant={showSessions() ? "ghost" : "secondary"}
          aria-pressed={showSessions() ? "false" : "true"}
          onClick={() => setShowSessions(false)}
        >
          Tasks
        </Button>
        <Button
          size="sm"
          variant={showSessions() ? "secondary" : "ghost"}
          aria-pressed={showSessions() ? "true" : "false"}
          onClick={() => setShowSessions(true)}
        >
          Sessions
        </Button>
      </nav>
      <div class={showSessions() ? "hidden" : "contents"}>
        <Show when={props.openChat} fallback={<CoordinatorPage session={session} start={start} adopt={adopt} />}>
          <OpenCoordinator {...props} />
        </Show>
      </div>
      {/* Claimed workers wait only in this window, and the app may drop its bar. */}
      <Show when={session.group()?.claimed && !bars().includes(session.key)}>
        <ApprovalBar {...props} standIn />
      </Show>
      <div class={showSessions() ? "hidden" : "contents"}>
        <TasksPage session={session} />
      </div>
      <Show when={showSessions()}>
        <SessionsPage
          session={session}
          spaceId={props.spaceId}
          focus={(tabId) => {
            props.close();
            props.focus(tabId);
          }}
        />
      </Show>
      <Show when={session.error()}>
        <p role="alert" class="select-text break-words text-destructive">
          {errorText(session.error())}
        </p>
      </Show>
    </aside>
  );
}

export type { Team } from "./workerSessionModel";

export type { Member } from "./workerSessionModel";

export type { Reach } from "./workerSessionModel";

export type { WorkerRequest } from "./workerSessionModel";

export type { PasteState } from "./workerSessionModel";

export type { Run } from "./workerSessionModel";

export type { TaskStatus } from "./workerSessionModel";

export type { TaskReason } from "./workerSessionModel";

export type { TaskItem } from "./workerSessionModel";

export type { WorkerMessage } from "./workerSessionModel";

export type { FinishedTask } from "./workerSessionModel";

export type { CoordinatorState } from "./workerSessionModel";

export type { Allowed } from "./workerSessionModel";

export type { DetectedAgent } from "./workerSessionModel";

export type { WorkerResult } from "./workerSessionModel";

export type { WorkerSessionProps } from "./workerSessionModel";

export type { WorkerPanelProps } from "./workerSessionModel";

export type { GroupReview } from "./workerSessionModel";

export type { Continuing } from "./workerSessionModel";

export { sessionKey } from "./workerSessionModel";

export type { WorkerSession } from "./workerSession";

export { createSession } from "./workerSession";

export { setBars } from "./workerSessionModel";
