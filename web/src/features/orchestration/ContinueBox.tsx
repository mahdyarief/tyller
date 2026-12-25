import { Button } from "@/ui/button";
import { Textarea } from "@/ui/textarea";
import { onSettled, Show } from "solid-js";
import { agentName, TrustHint } from "./AgentSelect";
import type { WorkerSession } from "./WorkerPanel";

/** One follow-up text in the row of its task. Start is the approval. */
export default function ContinueBox(props: {
  session: WorkerSession;
  /** Off while a worker runs on the task or without the right to start one. */
  canStart: boolean;
}) {
  const session = props.session;
  let box: HTMLDivElement | undefined;
  let field: HTMLTextAreaElement | undefined;
  onSettled(() => field?.focus({ preventScroll: true }));
  const held = () => session.continuing();
  const about = () => {
    const member = held()?.member;
    if (!member) return "";
    return [
      member.title,
      member.tabName,
      agentName(member.provider),
      member.model,
      member.role,
    ]
      .filter(Boolean)
      .join(" · ");
  };
  /** The old agent may still be open; the host ends it first. */
  const openTab = () => {
    const member = held()?.member;
    const run = session.runs().find((item) => item.runId === member?.origin);
    return run?.tabId !== undefined ? run.tabName : undefined;
  };
  function close() {
    const row = box?.closest("article");
    session.closeContinue();
    row?.querySelector<HTMLElement>("[data-continue]")?.focus();
  }
  return (
    <div
      ref={(el) => {
        box = el;
      }}
      role="group"
      aria-label="Continue"
      class="flex min-w-0 flex-col gap-2 border-l-2 border-koma-accent pl-2"
      onKeyDown={(e) => {
        if (e.key !== "Escape" || e.isComposing || session.busy()) return;
        e.preventDefault();
        e.stopPropagation();
        close();
      }}
    >
      <p class="break-words text-koma-dim">{about()}</p>
      <label class="flex min-w-0 flex-col gap-1">
        What should it do next?
        <Textarea
          ref={(el: HTMLTextAreaElement) => {
            field = el;
          }}
          class="max-h-60"
          value={held()?.text ?? ""}
          readonly={session.busy()}
          onInput={(e) => session.typeContinue(e.currentTarget.value)}
        />
      </label>
      <Show when={openTab()}>
        {(name) => (
          <p class="break-words text-koma-dim">
            If {name()} is still running, approving ends it first.
          </p>
        )}
      </Show>
      <TrustHint
        agents={[held()?.member.provider ?? ""]}
        asked={session.catalog()?.trustAsked}
      />
      <Show when={held()?.error}>
        {(error) => (
          <p role="alert" class="select-text break-words text-destructive">
            {error()}
          </p>
        )}
      </Show>
      <div class="flex flex-wrap gap-2">
        <Button
          disabled={session.busy() || !props.canStart || !held()?.text.trim()}
          onClick={() => void session.startContinue()}
        >
          Start
        </Button>
        <Button variant="outline" disabled={session.busy()} onClick={close}>
          Cancel
        </Button>
      </div>
    </div>
  );
}
