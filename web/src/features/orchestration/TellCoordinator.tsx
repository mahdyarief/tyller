import { Button } from "@/ui/button";
import { Textarea } from "@/ui/textarea";
import { createSignal, onCleanup, Show } from "solid-js";
import { errorText, newRequestId } from "./approveGroup";

export type Tell = (text: string, request: string) => Promise<void>;

/** The way to instruct on a task whose worker has reported: its Coordinator reads it. */
export function TellCoordinator(props: { title: string; tell?: Tell; open: boolean; onClose: () => void }) {
  const [text, setText] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal("");
  const [sent, setSent] = createSignal(false);
  // The same words keep their id, so a second try cannot start a second turn.
  let request = "";
  let alive = true;
  onCleanup(() => {
    alive = false;
  });
  function close(done: boolean) {
    setSent(done);
    setError("");
    props.onClose();
  }
  async function send() {
    const words = text().trim();
    if (busy() || !words || !props.tell) return;
    request ||= newRequestId();
    setBusy(true);
    setError("");
    try {
      await props.tell(words, request);
      if (!alive) return;
      request = "";
      setText("");
      close(true);
    } catch (e) {
      if (alive) setError(errorText(e));
    } finally {
      if (alive) setBusy(false);
    }
  }
  return (
    <Show
      when={props.open}
      fallback={
        <Show when={sent()}>
          <span role="status" class="text-koma-dim">Sent to Coordinator.</span>
        </Show>
      }
    >
      <form class="flex w-full min-w-0 flex-col gap-2" aria-label={`Message Coordinator about ${props.title}`}
        onSubmit={(e) => { e.preventDefault(); void send(); }}>
        <Textarea ref={(el) => { setTimeout(() => el.focus()); }} aria-label="Message to Coordinator"
          placeholder="What should happen next?" maxlength={2000} value={text()} disabled={busy()}
          onInput={(e) => { request = ""; setText(e.currentTarget.value); }} />
        <div class="flex flex-wrap gap-2">
          <Button size="sm" type="submit" disabled={busy() || !props.tell || !text().trim()}>Send</Button>
          <Button size="sm" variant="outline" disabled={busy()} onClick={() => close(false)}>Cancel</Button>
        </div>
        <Show when={error()}>
          <p role="alert" class="select-text break-words text-destructive">{error()}</p>
        </Show>
      </form>
    </Show>
  );
}
