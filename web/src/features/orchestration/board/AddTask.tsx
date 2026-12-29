import { Button } from "@/ui/button";
import { Input } from "@/ui/input";
import { Label } from "@/ui/label";
import { Select } from "@/ui/select";
import { Textarea } from "@/ui/textarea";
import { createSignal, createUniqueId, onSettled, Show, untrack } from "solid-js";
import { addErrorText, checkDraft, createRequestIds, type DraftProblem } from "./addTaskState";
import type { BoardReply, BoardSpace, NewTask } from "./boardRequests";

/** Adds one planned task after another; it starts no worker. */
export default function AddTask(props: {
  /** Where this person may add. */
  spaces: readonly BoardSpace[];
  /** The Space to start with. Later only the person changes it. */
  spaceId: string;
  add: (space: BoardSpace, task: NewTask) => Promise<BoardReply>;
  onAdded: (space: BoardSpace, reply: BoardReply) => void;
  close: () => void;
}) {
  const id = createUniqueId();
  const ids = createRequestIds();
  let titleField!: HTMLInputElement;
  const [title, setTitle] = createSignal("");
  const [note, setNote] = createSignal("");
  const [chosen, setChosen] = createSignal(untrack(() => props.spaceId));
  const [sending, setSending] = createSignal(false);
  const [problem, setProblem] = createSignal<DraftProblem>();
  const [added, setAdded] = createSignal("");
  const target = () => props.spaces.find((space) => space.spaceId === chosen());
  onSettled(() => titleField.focus());

  // Two presses can arrive before the disabled state is drawn.
  let busy = false;
  async function submit() {
    if (busy) return;
    const space = target();
    const checked = checkDraft({
      spaceId: space?.spaceId,
      title: title(),
      note: note(),
    });
    setAdded("");
    if ("problem" in checked) {
      setProblem(checked.problem);
      return;
    }
    if (!space) return;
    busy = true;
    setSending(true);
    setProblem(undefined);
    try {
      const reply = await props.add(space, {
        requestId: ids.idFor(space.spaceId, checked.task),
        ...checked.task,
      });
      ids.stored();
      setTitle("");
      setNote("");
      setAdded(`Added to the backlog of ${space.name}.`);
      props.onAdded(space, reply);
    } catch (error) {
      setProblem({ error: addErrorText(error, space.name) });
    } finally {
      busy = false;
      setSending(false);
      // Disabled fields lose the focus.
      queueMicrotask(() => titleField.isConnected && titleField.focus());
    }
  }

  const wrong = (field: DraftProblem["field"]) =>
    problem()?.field === field ? "true" : undefined;
  return (
    <form
      aria-label="Add a task to the backlog"
      class="grid min-w-0 shrink-0 gap-2 rounded-md border border-koma-border bg-koma-panel p-3"
      onSubmit={(event) => {
        event.preventDefault();
        void submit();
      }}
    >
      <div class="flex min-w-0 flex-wrap items-center gap-2">
        <Label for={`${id}-title`} class="sr-only">Title</Label>
        <Input
          ref={titleField}
          id={`${id}-title`}
          class="min-w-0 flex-1 basis-48"
          placeholder="What needs doing?"
          autocomplete="off"
          value={title()}
          disabled={sending()}
          aria-invalid={wrong("title")}
          aria-describedby={problem() ? `${id}-problem` : undefined}
          onInput={(event) => setTitle(event.currentTarget.value)}
        />
        <Show when={props.spaces.length !== 1 || !target()}>
          <Select
            label="Space"
            class="min-w-0 max-w-full"
            value={target()?.spaceId ?? ""}
            options={[
              { value: "", label: "Choose a Space", disabled: true },
              ...props.spaces.map((space) => ({
                value: space.spaceId,
                label: space.name,
              })),
            ]}
            describedBy={wrong("space") && `${id}-problem`}
            disabled={sending()}
            onChange={setChosen}
          />
        </Show>
      </div>
      <Label for={`${id}-note`} class="sr-only">Note</Label>
      <Textarea
        id={`${id}-note`}
        class="max-h-32 min-h-12"
        placeholder="Short note (optional)"
        value={note()}
        disabled={sending()}
        aria-invalid={wrong("note")}
        aria-describedby={problem() ? `${id}-problem` : undefined}
        onInput={(event) => setNote(event.currentTarget.value)}
      />
      <div class="flex min-w-0 flex-wrap items-center gap-2">
        <Show when={problem()}>
          {(found) => (
            <p
              id={`${id}-problem`}
              role="alert"
              class="min-w-0 flex-1 break-words text-destructive"
            >
              {found().error}
            </p>
          )}
        </Show>
        <p
          role="status"
          class={problem() ? "sr-only" : "min-w-0 flex-1 break-words text-koma-dim"}
        >
          {added()}
        </p>
        <Button size="sm" variant="ghost" onClick={() => props.close()}>
          Close
        </Button>
        <Button type="submit" size="sm" disabled={sending() || !props.spaces.length}>
          {sending() ? "Adding…" : "Add task"}
        </Button>
      </div>
    </form>
  );
}
