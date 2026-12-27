import { Button } from "@/ui/button";
import { Show } from "solid-js";
import { newRequestId } from "./approveGroup";
import { PasteText } from "./PasteText";
import type { WorkerSession } from "./workerSession";

// Open a real, owner-operated terminal. No bot action or PTY input.
export function FreebuffTerminal(props: { session: WorkerSession }) {
  const session = props.session;
  const current = () => session.catalog()?.coordinatorState;
  const running = () => current()?.state === "running";
  const tab = () => running() && current()?.provider === "freebuff" ? current()?.tabId : undefined;
  function open() {
    if (session.busy() || !session.catalog()?.canStartFreebuff) return;
    const id = tab();
    if (id != null) return session.focus(id);
    if (running() || !session.catalog()?.mcp) return;
    void session.act({
      kind: "startCoordinator", provider: "freebuff", command: "freebuff", requestId: newRequestId(),
    });
  }
  return (
    <Show when={session.catalog()?.canStartFreebuff}>
      <div class="flex flex-col gap-1 border-b border-border pb-2">
        <Button size="sm" variant="outline" onClick={open}
          disabled={session.busy() || (tab() == null && (running() || !session.catalog()?.mcp))}>
          {tab() != null ? "Return to Freebuff" : "Open Freebuff terminal"}
        </Button>
        <p class="text-koma-dim">
          {running() && tab() == null ? "Close the running coordinator terminal first."
            : !session.catalog()?.mcp ? "Turn on Space tools in Advanced first."
            : "Type directly and stay present. Freebuff gets a read-only copy of Space memory at launch. It cannot save memory. Review and save summaries in Memory yourself."}
        </p>
        <Show when={tab() != null && current()?.paste}>
          {(text) => (
            <details>
              <summary>Manual instructions if tools are missing</summary>
              <PasteText text={text()} tabId={tab()} focus={session.focus} />
            </details>
          )}
        </Show>
        <Show when={session.error()}><p role="alert">{session.error()}</p></Show>
      </div>
    </Show>
  );
}
