import { errorMessage } from "@/core/errorMessage";
import { Button } from "@/ui/button";
import { createSignal, For, onCleanup, Show } from "solid-js";
import QuestionChoices from "./QuestionChoices";
import { errorText } from "./approveGroup";
import type { Run, WorkerRequest, WorkerResult } from "./WorkerPanel";

type Scope = {
  spaceId: string;
  activationEpoch: number;
  bootId: string;
};

type Props = {
  scope: Scope;
  run: Run;
  disabled: boolean;
  send: (request: WorkerRequest) => Promise<WorkerResult>;
  onOpen?: (path: string, opened?: boolean) => void;
};

function nextRequestId() {
  return Array.from(crypto.getRandomValues(new Uint8Array(16)), (n) =>
    n.toString(16).padStart(2, "0"),
  ).join("");
}

const NOT_OPENED = new Set([
  "not_found",
  "permission_denied",
  "permission denied",
]);

/** Opens a reported file by the path the host gives back for it. */
export function OpenFileButton(props: {
  scope: Scope;
  runId: string;
  revision: number;
  path: string;
  label?: string;
  ariaLabel?: string;
  disabled: boolean;
  send: Props["send"];
  onOpen?: (path: string, opened?: boolean) => void;
}) {
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal("");
  let pending = false;
  let alive = true;
  onCleanup(() => {
    alive = false;
  });
  async function open() {
    if (pending || props.disabled) return;
    pending = true;
    setBusy(true);
    setError("");
    try {
      const { path, opened } = await props.send({
        ...props.scope,
        kind: "resolveArtifact",
        runId: props.runId,
        revision: props.revision,
        artifact: props.path,
      });
      if (!alive) return;
      if (!path) throw new Error("not_found");
      if (opened) props.onOpen?.(path, true);
      else props.onOpen?.(path);
    } catch (e) {
      if (alive)
        setError(
          NOT_OPENED.has(errorMessage(e))
            ? "This file cannot be opened. It was moved or deleted, or it is not in this Space."
            : errorText(e),
        );
    } finally {
      pending = false;
      if (alive) setBusy(false);
    }
  }
  return (
    <>
      <Button
        size="sm"
        variant="outline"
        disabled={busy() || props.disabled || !props.onOpen}
        aria-label={props.ariaLabel}
        onClick={() => void open()}
      >
        {props.label ?? "Open file"}
      </Button>
      <Show when={error()}>
        <p role="alert" class="select-text break-words text-destructive">
          {error()}
        </p>
      </Show>
    </>
  );
}

/** One message to a worker. Its draft stays until it is delivered. */
type MessageProps = {
  scope: Scope;
  run: Run;
  disabled: boolean;
  send: Props["send"];
  onSnapshot: (runs: Run[]) => void;
  /** The person asked for the form, so it takes the keyboard and can close. */
  onClose?: () => void;
};

export function MessageForm(props: MessageProps) {
  return (
    <Show keyed when={JSON.stringify([props.run.runId, props.run.revision, props.run.questionRevision])}>
      {(_key: string) => <MessageDraft {...props} />}
    </Show>
  );
}

function MessageDraft(props: MessageProps) {
  const [message, setMessage] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal("");
  let pending = false;
  let requestId = "";
  let key = "";
  let seq = 0;
  let alive = true;
  onCleanup(() => {
    alive = false;
  });

  const disabled = () =>
    props.disabled || !props.run.canSend || props.run.byHand || props.run.recipient === "coordinator";
  async function send(choice?: string) {
    if (!alive || pending || disabled()) return;
    const text = choice ?? message().trim();
    if (!text) return;
    if (text !== key) {
      key = text;
      requestId = nextRequestId();
    }
    pending = true;
    const current = ++seq;
    setBusy(true);
    setError("");
    try {
      const result = await props.send({
        ...props.scope,
        kind: "sendMessage",
        runId: props.run.runId,
        revision: props.run.revision,
        requestId,
        questionRevision: props.run.questionRevision,
        message: text,
      });
      if (!alive || current !== seq) return;
      props.onSnapshot(result.runs ?? []);
      setMessage("");
      key = "";
      requestId = "";
      props.onClose?.();
    } catch (e) {
      if (!alive || current !== seq) return;
      setError(errorText(e));
    } finally {
      pending = false;
      if (alive) setBusy(false);
    }
  }

  return (
    <form
      aria-label={`Send message to ${props.run.tabName}`}
      class="flex min-w-0 flex-col gap-1"
      onSubmit={(e) => {
        e.preventDefault();
        void send();
      }}
    >
      <QuestionChoices run={props.run} disabled={!!disabled() || busy()} answer={send} />
      <textarea
        ref={(el) => {
          if (props.onClose) setTimeout(() => el.focus());
        }}
        aria-label={`Message to ${props.run.tabName}`}
        placeholder={`Message to ${props.run.tabName}`}
        class="min-h-16 resize-y border border-koma-border bg-koma-bg p-2 text-xs"
        value={message()}
        disabled={busy() || disabled()}
        onInput={(e) => setMessage(e.currentTarget.value)}
      />
      <div class="flex flex-wrap gap-2">
        <Button
          size="sm"
          type="submit"
          disabled={busy() || disabled() || !message().trim()}
        >
          Send
        </Button>
        <Show when={props.onClose}>
          <Button
            size="sm"
            variant="outline"
            disabled={busy()}
            onClick={() => props.onClose?.()}
          >
            Cancel
          </Button>
        </Show>
      </div>
      <Show when={error()}>
        <p role="alert" class="select-text text-destructive">
          {error()}
        </p>
      </Show>
    </form>
  );
}

/** The files a worker reported and the messages of its run. */
export default function WorkerHandoff(props: Props) {
  const openButton = (path: () => string) => (
    <OpenFileButton
      {...props}
      runId={props.run.runId}
      revision={props.run.revision}
      path={path()}
      label={`Open ${path()}`}
      ariaLabel={`Open artifact ${path()} for ${props.run.tabName}`}
      disabled={props.disabled}
    />
  );

  return (
    <div class="flex flex-col gap-1">
      <Show when={props.run.artifact}>{(path) => openButton(path)}</Show>
      <Show when={props.run.messages?.length}>
        <div
          role="group"
          aria-label={`Inbox for ${props.run.tabName}`}
          class="flex flex-col gap-1 border-l-2 border-koma-border pl-2"
        >
          <For each={props.run.messages}>
            {(entry) => (
              <div class="flex flex-col gap-1">
                <p class="select-text whitespace-pre-wrap break-all">
                  <span class="text-koma-dim">{entry.sender}: </span>
                  {entry.text}
                </p>
                <Show when={entry.artifact}>{(path) => openButton(path)}</Show>
              </div>
            )}
          </For>
        </div>
      </Show>
    </div>
  );
}

export function canFollowUp(run?: Run, finished?: string) {
  if (finished === "unknown" || finished === "failed") return false;
  if (run?.status === "unknown") return false;
  if (!run || (run.status !== "failed" && !run.canRetry)) return true;
  return run.canRetry === true && run.canStop === true && !run.byHand && run.tabId != null;
}
