import { Disclosure } from "@/ui/disclosure";
import { For, Show } from "solid-js";
import { agentName } from "./AgentSelect";
import { ChatMarkdown } from "./coordinator-chat/ChatMarkdown";
import { PathText } from "./PathText";
import { conversationLabel, formatTaskTime, type TaskRowData } from "./TaskRowModel";
import { OpenFileButton } from "./WorkerHandoff";
import type { WorkerSession } from "./WorkerPanel";

/** The report of one attempt as formatted text, and its file. */
export function AttemptOutput(props: { session: WorkerSession; item: TaskRowData; report?: string }) {
  const session = props.session;
  return (
    <>
      <Show when={props.report}>
        {(text) => <ChatMarkdown text={text()} />}
      </Show>
      <Show when={props.item.artifact}>
        {(path) => (
          <div class="flex min-w-0 flex-wrap items-center gap-2">
            <PathText path={path()} />
            <Show when={session.onOpenFile}>
              <OpenFileButton
                scope={session.scope}
                runId={props.item.id}
                revision={props.item.revision ?? 0}
                path={path()}
                disabled={session.busy()}
                send={session.send}
                onOpen={session.onOpenFile}
              />
            </Show>
          </div>
        )}
      </Show>
    </>
  );
}

/** The attempts before the one that the card shows. */
export function EarlierAttempts(props: { session: WorkerSession; items: TaskRowData[]; now: number }) {
  const summary = () => {
    const count = props.items.length;
    const kind = props.items.every((item) => item.state === "failed") ? "failed" : "earlier";
    return `${count} ${kind} ${count === 1 ? "attempt" : "attempts"}`;
  };
  return (
    <Show when={props.items.length}>
      <Disclosure summary={summary()}>
        <ul class="pl-5">
          <For each={props.items} keyed={(item) => item.id}>
            {(item) => (
              <li class="min-w-0 break-words py-1">
                <p class="text-koma-dim">
                  {[
                    item().retryOf && "Retry",
                    item().tabName,
                    item().provider && agentName(item().provider ?? ""),
                    item().account,
                    conversationLabel(item().conversation),
                    item().state,
                    formatTaskTime(item().endedAt ?? item().updatedAt, props.now, false),
                  ].filter(Boolean).join(" · ")}
                </p>
                <AttemptOutput session={props.session} item={item()} report={item().report} />
              </li>
            )}
          </For>
        </ul>
      </Disclosure>
    </Show>
  );
}
