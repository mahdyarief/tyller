import { Button } from "@/ui/button";
import { Textarea } from "@/ui/textarea";
import { createSignal, onCleanup, Show } from "solid-js";
import { errorText, newRequestId } from "./approveGroup";

export type Tell = (text: string, request: string) => Promise<void>;

/** The way to instruct on a task whose worker has reported: its Coordinator reads it. */
export function TellCoordinator(props: { title: string; tell?: Tell }) {
  const [open, setOpen] = createSignal(false);
  const [text, setText] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal("");
  const [sent, setSent] = createSignal(false);
  // The same words keep their id, so a second try cannot start a second turn.
  let request = "";
  let trigger: HTMLButtonElement | undefined;
  let alive = true;
  onCleanup(() => {
    alive = false;
  });
  function show(value: boolean) {
    setOpen(value);
    setError("");
    if (!value) setTimeout(() => trigger?.focus());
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
      setSent(true);
      show(false);
    } catch (e) {
      if (alive) setError(errorText(e));
    } finally {
      if (alive) setBusy(false);
    }
  }
  const touch = "max-sm:min-h-11 pointer-coarse:min-h-11";
  return (
    <Show when={props.tell || open()}>
      <Show
        when={open()}
        fallback={
          <>
            <Button ref={(el) => { trigger = el; }} size="sm" variant="outline" class={touch}
              onClick={() => { setSent(false); show(true); }}>
              Message Coordinator
            </Button>
            <Show when={sent()}>
              <span role="status" class="text-koma-dim">Sent to Coordinator.</span>
            </Show>
          </>
        }
      >
        <form class="flex w-full min-w-0 flex-col gap-2" aria-label={`Message Coordinator about ${props.title}`}
          onSubmit={(e) => { e.preventDefault(); void send(); }}>
          <Textarea ref={(el) => { setTimeout(() => el.focus()); }} aria-label="Message to Coordinator"
            placeholder="What should happen next?" maxlength={2000} value={text()} disabled={busy()}
            onInput={(e) => { request = ""; setText(e.currentTarget.value); }} />
          <div class="flex flex-wrap gap-2">
            <Button size="sm" type="submit" class={touch} disabled={busy() || !props.tell || !text().trim()}>Send</Button>
            <Button size="sm" variant="outline" class={touch} disabled={busy()} onClick={() => show(false)}>Cancel</Button>
          </div>
          <Show when={error()}>
            <p role="alert" class="select-text break-words text-destructive">{error()}</p>
          </Show>
        </form>
      </Show>
    </Show>
  );
}
