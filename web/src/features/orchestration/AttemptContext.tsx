import { Disclosure } from "@/ui/disclosure";
import { For, Loading, lazy, Show } from "solid-js";
import { agentName } from "./AgentSelect";
import { PathText } from "./PathText";
import { conversationLabel, formatTaskTime, type TaskRowData, type taskAttempts } from "./TaskRowModel";
import { OpenFileButton } from "./WorkerHandoff";
import type { WorkerSession } from "./WorkerPanel";

const ChatMarkdown = lazy(async () => ({ default: (await import("./coordinator-chat/ChatMarkdown")).ChatMarkdown }));

/** What a closed card says of its attempts when it has no reason to show. */
export function AttemptContext(props: { attempts: ReturnType<typeof taskAttempts> }) {
  const summary = () => {
    const { current, history } = props.attempts;
    const item = current ?? history[0];
    if (!item) return "";
    return [!current && "Last available", item.retryOf && "Retry", item.report && `Report: ${item.report}`]
      .filter(Boolean).join(" · ");
  };
  return (
    <Show when={summary()}>
      {(line) => <p class="min-w-0 truncate text-koma-dim">{line()}</p>}
    </Show>
  );
}

/** The report of one attempt as formatted text, and its file. */
export function AttemptOutput(props: { session: WorkerSession; item: TaskRowData; report?: string }) {
  const session = props.session;
  return (
    <>
      <Show when={props.report}>
        {(text) => (
          <Loading fallback={<p class="whitespace-pre-wrap break-words">{text()}</p>}>
            <ChatMarkdown report text={text()} />
          </Loading>
        )}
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
