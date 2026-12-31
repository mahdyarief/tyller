import type { SpaceView_Serialize } from "@/core/commands";
import { useTopic } from "@/core/state";
import { Button } from "@/ui/button";
import { IconButton } from "@/ui/icon-button";
import { Cancel01Icon } from "@hugeicons/core-free-icons";
import { createEffect, createSignal, Show } from "solid-js";
import ApprovalBar from "./ApprovalBar";
import { errorText } from "./approveGroup";
import CoordinatorPage from "./CoordinatorPage";
import { isCoordinator } from "./coordinatorTab";
import SessionsPage from "./SessionsPage";
import type { StopRequest } from "./StopRequests";
import TasksPage from "./TasksPage";
import { createSession } from "./workerSession";
import type { WorkerPanelProps } from "./workerSessionModel";
import { bars, sessionKey } from "./workerSessionModel";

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
  if (props.chat) return (
    <CoordinatorPage session={session}
      chat focused={props.focused} toggleTasks={props.toggleTasks} />
  );
  return (
    <aside
      aria-label="Tasks"
      class="flex h-full w-full max-w-full min-w-0 flex-col gap-3 overflow-x-hidden md:gap-2! overflow-y-auto border-l border-koma-border bg-koma-panel p-3 text-xs text-koma-fg"
    >
      {/* One row beside the chat. A phone keeps the tabs in their own. */}
      <header class="flex min-w-0 flex-wrap items-center gap-3 md:gap-1!">
        <strong
          class="min-w-0 flex-[1_1_4rem] truncate"
          title={`Tasks · ${props.name}`}
        >
          <span class="md:sr-only">Tasks · </span>
          {props.name}
        </strong>
        <nav aria-label="Tasks and sessions" class="flex gap-1 max-md:order-last max-md:basis-full">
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
          <Show when={props.openBoard}>
            <Button size="sm" variant="ghost" class="ml-auto" onClick={() => props.openBoard?.()}>
              Board
            </Button>
          </Show>
        </nav>
        <IconButton label="Close" icon={Cancel01Icon} onClick={props.close} />
      </header>
      <div class={showSessions() ? "hidden" : "contents"}>
        <Show when={props.openChat} fallback={<CoordinatorPage session={session} />}>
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

export type { WorkerSession } from "./workerSession";
export { createSession } from "./workerSession";
export type { Allowed, Continuing, CoordinatorState, DetectedAgent, FinishedTask, GroupReview, Member, PasteState, Reach, Run, TaskItem, TaskReason, TaskStatus, Team, WorkerMessage, WorkerPanelProps, WorkerRequest, WorkerResult, WorkerSessionProps } from "./workerSessionModel";
export { sessionKey, setBars } from "./workerSessionModel";
