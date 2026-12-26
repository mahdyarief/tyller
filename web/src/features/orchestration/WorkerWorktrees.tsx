import {
  commands,
  type TaskCreated,
  type WorktreeCard_Serialize as Card,
  type GitBranchEntry_Serialize,
  type TreeOperation,
} from "@/core/commands";
import { errorMessage } from "@/core/errorMessage";
import { hasFullAccess, isRemoteWorkspace } from "@/core/remoteWorkspace";
import { lossOf, RemoveWorktree } from "../source-control/RemoveWorktree";
import { treeState } from "./worktreeCard";
import { Button } from "@/ui/button";
import { createSignal, For, onSettled, Show, untrack } from "solid-js";

type Props = {
  root: string;
  spaceId: string;
  onOpen: (path: string) => void;
};

export default function WorkerWorktrees(props: Props) {
  return (
    <Show keyed when={JSON.stringify([props.spaceId, props.root])}>
      {(_identity) => <Worktrees {...props} />}
    </Show>
  );
}

function Worktrees(props: Props) {
  const root = untrack(() => props.root);
  const space = untrack(() => props.spaceId);
  const writable = () => !isRemoteWorkspace() || hasFullAccess();
  const [tasks, setTasks] = createSignal<Card[]>([]);
  const [checking, setChecking] = createSignal(true);
  const [fresh, setFresh] = createSignal(false);
  const [selected, setSelected] = createSignal<Card>();
  const [branches, setBranches] = createSignal<GitBranchEntry_Serialize[]>([]);
  let disposed = false;
  const [name, setName] = createSignal("");
  const [created, setCreated] = createSignal<TaskCreated>();
  const [error, setError] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  let generation = 0;
  // Solid may batch two clicks before the disabled state is committed.
  let pending = false;

  async function load() {
    const current = ++generation;
    setChecking(true);
    setFresh(false);
    setSelected(undefined);
    setError("");
    try {
      const list = await commands.taskWorktreeView(root, space);
      if (current !== generation) return;
      setTasks(list);
      setFresh(true);
      setError("");
    } catch (e) {
      // Keep the existing worktrees listed when a reload cannot reach Git.
      if (current === generation) setError(errorMessage(e));
    } finally {
      if (current === generation) setChecking(false);
    }
  }

  onSettled(() => {
    void load();
    return () => {
      disposed = true;
      generation++;
    };
  });

  async function create() {
    const clean = name().trim();
    if (!clean || pending || !writable() || checking()) return;
    pending = true;
    setBusy(true);
    setError("");
    setCreated(undefined);
    setSelected(undefined);
    try {
      // The setup script returned with the result is never run here.
      const result = await commands.taskWorktreeCreate(
        root,
        { name: clean, base: null },
        null,
      );
      if (disposed) return;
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

  const locked = () => busy() || checking() || !fresh();
  async function act(
    row: Card,
    operation: TreeOperation,
    confirmed = false,
    ref?: string,
  ) {
    if (
      pending ||
      disposed ||
      locked() ||
      !writable() ||
      !tasks().includes(row)
    )
      return;
    pending = true;
    setBusy(true);
    setError("");
    try {
      if (operation !== "open" && !confirmed) {
        setSelected(undefined);
        if (operation === "remove" && row.taskId == null) {
          const result = await commands.gitListBranches(root, null);
          setBranches(result.branches);
        }
        setSelected(row);
        return;
      }
      if (confirmed && selected() !== row) return;
      setSelected(undefined);
      const result = await commands.taskWorktreeAction(root, space, {
        operation,
        path: row.path,
        id: row.id,
        tip: row.checkout?.head ?? null,
        branch: row.branch,
        revision: row.revision,
        destination: ref ?? row.destination,
      });
      if (disposed) return;
      if (operation === "open") props.onOpen(row.path);
      else {
        setCreated(undefined);
        await load();
        if (result && !result.removed) setError(lossOf(result));
      }
    } catch (e) {
      setFresh(false);
      setError(errorMessage(e));
    } finally {
      pending = false;
      setBusy(false);
    }
  }

  return (
    <aside
      aria-label="Worker worktrees"
      class="flex w-full min-w-0 flex-col gap-3 py-3 text-xs text-koma-fg wrap-anywhere"
    >
      <header class="flex items-center gap-2">
        <strong class="flex-1 truncate">Worktrees · {root}</strong>
        <Button
          size="sm"
          variant="ghost"
          disabled={busy() || checking()}
          onClick={() => void load()}
        >
          Reload
        </Button>
      </header>
      <Show when={writable()} fallback={<p>Read only</p>}>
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
            <Button
              type="submit"
              size="xs"
              disabled={busy() || checking() || !name().trim()}
            >
              Create worktree
            </Button>
          </div>
        </form>
        <p class="text-[11px] text-muted-foreground">
          Copies configured files. Setup scripts stay off.
        </p>
      </Show>
      {checking() && <p role="status">Checking worktrees…</p>}
      <Show when={error()}>
        <p role="alert" class="text-[11px] text-destructive">
          {error()}
        </p>
      </Show>
      <Show keyed when={created()}>
        {(result) => (
          <section aria-label="Created worktree">
            Created <code>{result.task.branch}</code> at {result.task.path}.
            Setup script was not run <code>{result.setupScript}</code>
            <p class="text-destructive">
              {result.includeTruncated && "Some copies may be missing."}
            </p>
            <For each={result.skipped}>
              {(item) => (
                <p>
                  Skipped {item.path} · {item.reason}
                </p>
              )}
            </For>
          </section>
        )}
      </Show>
      <section aria-label="Worktree list" class="space-y-2">
        {fresh() && !tasks().length && "No worktrees yet."}
        <For each={tasks()}>
          {(row) => {
            const status = treeState(row);
            const forget = row.canForget && !row.inUse;
            const operation = forget ? "forget" : "remove";
            return (
              <article
                class="min-w-0 space-y-2 rounded-lg border border-koma-border bg-koma-panel p-3"
                data-worktree={row.path}
              >
                <div class="flex flex-wrap items-start justify-between gap-2">
                  <strong>
                    {row.taskId != null ? `#${row.taskId} · ` : ""}
                    {row.name ?? "Git worktree"}
                  </strong>
                  <span class="rounded bg-muted px-2 py-0.5 text-[11px]">
                    {status.state}
                  </span>
                </div>
                <p class="text-koma-dim">
                  {row.agent ??
                    (row.id ? "Manual · No worker" : "Not managed by Tyller")}
                </p>
                <div class="flex flex-wrap gap-x-4 gap-y-1">
                  <span>
                    Branch <code>{row.branch ?? "Detached"}</code>
                  </span>
                  <span>
                    Base{" "}
                    <code title={row.base ?? undefined}>
                      {row.base?.slice(0, 10) ?? "Not recorded"}
                    </code>
                  </span>
                </div>
                <details class="text-koma-dim">
                  <summary class="cursor-pointer">
                    Folder · {row.path.split(/[\\/]/).pop()}
                  </summary>
                  <code>{row.path}</code>
                </details>
                {status.why && <p>{status.why}</p>}
                <Show when={writable()}>
                  <div class="flex flex-wrap gap-2">
                    <Show when={row.canOpen}>
                      <Button
                        size="sm"
                        variant="outline"
                        disabled={locked()}
                        onClick={() => void act(row, "open")}
                      >
                        Open workspace
                      </Button>
                    </Show>
                    <Show
                      when={(forget || status.remove) && selected() !== row}
                    >
                      <Button
                        size="sm"
                        variant="ghost"
                        disabled={locked()}
                        onClick={() => void act(row, operation)}
                      >
                        {forget ? "Forget record" : "Remove"}
                      </Button>
                    </Show>
                  </div>
                  <Show when={selected() === row}>
                    <Show
                      when={forget || row.taskId != null}
                      fallback={
                        <Show keyed when={row.checkout}>
                          {(tree) => (
                            <RemoveWorktree
                              tree={tree}
                              branches={branches()}
                              cancel={() => setSelected(undefined)}
                              confirm={(ref) =>
                                void act(row, "remove", true, ref)
                              }
                            />
                          )}
                        </Show>
                      }
                    >
                      <div class="w-full space-y-2 rounded-md bg-muted p-3">
                        <p>
                          {forget
                            ? `Forget ${row.path}? Keep files, branch and Git registration.`
                            : `Remove ${row.path} if merged into ${row.destination}? Keep ${row.branch}.`}
                        </p>
                        <div class="flex flex-wrap justify-end gap-2">
                          <Button
                            size="sm"
                            variant="ghost"
                            onClick={() => setSelected(undefined)}
                          >
                            Cancel
                          </Button>
                          <Button
                            size="sm"
                            variant="destructive"
                            disabled={locked()}
                            onClick={() => void act(row, operation, true)}
                          >
                            {forget ? "Confirm forget" : "Confirm removal"}
                          </Button>
                        </div>
                      </div>
                    </Show>
                  </Show>
                </Show>
              </article>
            );
          }}
        </For>
      </section>
    </aside>
  );
}
