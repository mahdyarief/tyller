import { commands, type TaskCreated, type TaskRecord } from "@/core/commands";
import { errorMessage } from "@/core/errorMessage";
import { Button } from "@/ui/button";
import { createSignal, For, onSettled, Show, untrack } from "solid-js";

type Props = {
  root: string;
  onOpen: (path: string) => void;
};

export default function WorkerWorktrees(props: Props) {
  return (
    <Show keyed when={props.root}>
      {(root) => <Worktrees root={root} onOpen={props.onOpen} />}
    </Show>
  );
}

function Worktrees(props: Props) {
  const root = untrack(() => props.root);
  const [tasks, setTasks] = createSignal<TaskRecord[]>([]);
  const [name, setName] = createSignal("");
  const [created, setCreated] = createSignal<TaskCreated>();
  const [error, setError] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  let generation = 0;
  // Solid may batch two clicks before the disabled state is committed.
  let pending = false;

  async function load() {
    const current = ++generation;
    try {
      const list = await commands.taskWorktreeList(root, null);
      if (current !== generation) return;
      setTasks(list);
      setError("");
    } catch (e) {
      // Keep the existing worktrees listed when a reload cannot reach Git.
      if (current === generation) setError(errorMessage(e));
    }
  }

  onSettled(() => {
    void load();
    return () => {
      generation++;
    };
  });

  async function create() {
    const clean = name().trim();
    if (!clean || pending) return;
    pending = true;
    setBusy(true);
    setError("");
    setCreated(undefined);
    try {
      // The setup script returned with the result is never run here.
      const result = await commands.taskWorktreeCreate(
        root,
        { name: clean, base: null },
        null,
      );
      setCreated(result);
      setName("");
      await load();
    } catch (e) {
      // A branch or directory conflict keeps the typed name for a retry.
      setError(errorMessage(e));
    } finally {
      pending = false;
      setBusy(false);
    }
  }

  return (
    <aside
      aria-label="Worker worktrees"
      class="flex h-full w-80 max-w-full flex-col gap-3 overflow-auto border-l border-koma-border bg-koma-panel p-3 text-xs text-koma-fg"
    >
      <header class="flex items-center gap-2">
        <strong class="flex-1 truncate">Worktrees · {root}</strong>
        <Button
          size="sm"
          variant="ghost"
          disabled={busy()}
          onClick={() => void load()}
        >
          Reload
        </Button>
      </header>
      <p class="text-[11px] text-muted-foreground">
        Creates an isolated Git worktree on a new branch from the current HEAD
        in its own directory. Existing include/shared files are copied, the
        setup script is not run automatically, and no worktree is opened,
        deleted or reset here, including dirty ones.
      </p>
      <form
        class="space-y-1.5"
        onSubmit={(e) => {
          e.preventDefault();
          void create();
        }}
      >
        <label class="block text-[11px]" for="worktree-name">
          New worktree name · branch from current HEAD
        </label>
        <div class="flex gap-1">
          <input
            id="worktree-name"
            type="text"
            value={name()}
            onInput={(e) => setName(e.currentTarget.value)}
            class="min-w-0 flex-1 rounded border border-border bg-background px-1.5 py-1 text-xs"
          />
          <Button type="submit" size="xs" disabled={busy() || !name().trim()}>
            Create worktree
          </Button>
        </div>
      </form>
      <Show when={error()}>
        <p role="alert" class="text-[11px] text-destructive">
          {error()}
        </p>
      </Show>
      <Show when={created()}>
        {(result) => (
          <section
            aria-label="Created worktree"
            class="space-y-1 border-l border-border pl-2.5 text-[11px]"
          >
            <p>
              Created <strong>{result().task.name}</strong> on branch{" "}
              <code>{result().task.branch}</code> at{" "}
              <code class="wrap-anywhere">{result().task.path}</code>. Setup
              script was not run
              <Show when={result().setupScript}>
                {" "}
                (<code>{result().setupScript}</code>)
              </Show>
              .
            </p>
            <Show when={result().includeTruncated}>
              <p class="text-destructive">
                Some include/shared files were not listed; copying may be
                incomplete.
              </p>
            </Show>
            <Show when={result().skipped.length}>
              <p>Conflicting copies were skipped:</p>
              <ul class="list-disc pl-4">
                <For each={result().skipped}>
                  {(item) => (
                    <li>
                      <code>{item.path}</code> — {item.reason}
                    </li>
                  )}
                </For>
              </ul>
            </Show>
          </section>
        )}
      </Show>
      <section aria-label="Worktree list" class="space-y-2">
        <Show
          when={tasks().length}
          fallback={
            <p class="text-[11px] text-muted-foreground">No worktrees yet.</p>
          }
        >
          <For each={tasks()}>
            {(task) => (
              <article
                class="space-y-1 rounded border border-border p-2 text-[11px]"
                data-worktree={task.id}
              >
                <div class="flex items-center gap-2">
                  <strong class="flex-1 truncate">{task.name}</strong>
                  <span class="text-muted-foreground">{task.status}</span>
                </div>
                <p>
                  Branch <code>{task.branch}</code>
                </p>
                <p class="wrap-anywhere">
                  <code>{task.path}</code>
                </p>
                <Button
                  type="button"
                  size="xs"
                  variant="ghost"
                  onClick={() => props.onOpen(task.path)}
                >
                  Open workspace
                </Button>
              </article>
            )}
          </For>
        </Show>
      </section>
    </aside>
  );
}
