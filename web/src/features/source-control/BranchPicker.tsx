import {
  commands,
  type GitBranchEntry_Serialize,
  type WorkspaceEnv,
  type WorktreeEntry_Serialize,
} from "@/core/commands";
import { notifyRepositoryChanged, worktreePathKey } from "@/core/gitChanges";
import { Icon } from "@/ui/icon";
import { Popover } from "@/ui/popover";
import { Spinner } from "@/ui/spinner";
import {
  Add01Icon,
  Delete02Icon,
  Folder01Icon,
  FolderAddIcon,
  GitBranchIcon,
  Tick02Icon,
} from "@hugeicons/core-free-icons";
import {
  createMemo,
  createSignal,
  type Element,
  For,
  onCleanup,
  Show,
} from "solid-js";
import { newBranchName, switchableBranches } from "../statusbar/lib/gitBranch";
import { lossOf, RemoveWorktree } from "./RemoveWorktree";

export { lossOf };

type Row = {
  id: string;
  kind: "branch" | "tree" | "newBranch" | "newTree";
  name: string;
  path?: string;
  current?: boolean;
  main?: boolean;
};
type Mutate = (
  label: string,
  perform: (root: string, env: WorkspaceEnv | null) => Promise<string>,
) => Promise<unknown> | undefined;

const short = (branch?: string | null) => branch?.replace(/^refs\/heads\//, "");

/** Finds, opens, creates and removes branches and worktrees. */
export function BranchPicker(props: {
  repo: string;
  env: WorkspaceEnv | null;
  label: string;
  title?: string;
  side?: "top" | "bottom";
  triggerClass: string;
  children: Element;
  busy: boolean;
  mutate: Mutate;
  onOpen?(path: string): void;
  onPin?(path: string): void;
  onFollow?(): void;
  onOpenSourceControl?(): void;
}) {
  const [branches, setBranches] = createSignal<GitBranchEntry_Serialize[]>();
  const [trees, setTrees] = createSignal<WorktreeEntry_Serialize[]>([]);
  const [error, setError] = createSignal<string>();
  const [query, setQuery] = createSignal("");
  const [index, setIndex] = createSignal(0);
  const [pending, setPending] = createSignal<WorktreeEntry_Serialize>();
  const [kept, setKept] = createSignal<{ path: string; why: string }>();
  const [worktreeBusy, setWorktreeBusy] = createSignal(false);
  const canManageTrees = () => !props.env || props.env.kind === "local";
  let request = 0;
  onCleanup(() => {
    ++request;
  });

  function load() {
    const id = ++request;
    const { repo, env } = props;
    setBranches(undefined);
    setTrees([]);
    setPending(undefined);
    setKept(undefined);
    setQuery("");
    setIndex(0);
    void refresh(id, repo, env);
  }

  async function refresh(id: number, repo: string, env: WorkspaceEnv | null) {
    setError(undefined);
    await Promise.all([
      commands.gitListBranches(repo, env).then(
        (result) => {
          if (id === request) setBranches(result.branches);
        },
        (reason) => {
          if (id === request) setError(String(reason));
        },
      ),
      canManageTrees()
        ? Promise.resolve()
            .then(() => commands.gitWorktreeList(repo, env))
            .then(
              (all) => {
                if (id === request) setTrees(all);
              },
              (reason) => {
                if (id === request) setError(String(reason));
              },
            )
        : undefined,
    ]);
  }

  const rows = createMemo<Row[]>(() => {
    const words = query().toLowerCase().split(/\s+/).filter(Boolean);
    const has = (...texts: (string | null | undefined)[]) => {
      const text = texts.join(" ").toLowerCase();
      return words.every((word) => text.includes(word));
    };
    const all = branches() ?? [];
    const local = switchableBranches(all);
    const found: Row[] = local
      .filter((entry) => has(entry.name))
      .map((entry) => ({
        id: `branch ${entry.name}`,
        kind: "branch",
        name: entry.name,
        current: entry.isHead,
      }));
    for (const { name, kind, worktreePath: path } of all)
      if (kind === "worktree" && path && has(name, path))
        found.push({
          id: `tree ${path}`,
          kind: "tree",
          name,
          path,
          main:
            worktreePathKey(path, props.env) ===
              worktreePathKey(props.repo, props.env) ||
            (trees().find((tree) => tree.path === path)?.isMain ?? true),
        });
    const wanted = newBranchName(query(), all);
    if (branches() && wanted)
      for (const kind of ["newBranch", "newTree"] as const)
        if (kind === "newBranch" || canManageTrees())
          found.push({ id: kind, kind, name: wanted });
    return found;
  });
  const at = () => Math.min(index(), rows().length - 1);

  async function addTree(name: string, exists: boolean) {
    if (props.busy || worktreeBusy()) return;
    const id = request;
    const { repo, env } = props;
    setWorktreeBusy(true);
    try {
      await props.mutate("Creating worktree…", async (root, workspace) => {
        const config = await commands.taskProjectConfig(root, workspace);
        const added = await commands.gitWorktreeAdd(
          root,
          {
            taskSlug: name,
            branch: { mode: exists ? "existingBranch" : "newBranch", name },
            include: config.worktree.include,
          },
          workspace,
        );
        if (id === request) {
          setQuery("");
          await refresh(id, repo, env);
        }
        return `Created worktree ${short(added.branch) ?? name}`;
      });
    } finally {
      setWorktreeBusy(false);
    }
  }

  function choose(row: Row) {
    if (row.path) props.onOpen?.(row.path);
    else if (row.kind === "newTree") void addTree(row.name, false);
    else if (!row.current)
      void props.mutate("Checking out…", async (root, env) => {
        if (row.kind === "newBranch")
          await commands.gitBranchCreate(root, row.name, null, env);
        await commands.gitCheckoutBranch(root, row.name, env);
        return `Checked out ${row.name}`;
      });
  }

  async function remove(integrationRef: string) {
    const tree = pending();
    if (!tree?.branch || !tree.head) return;
    const { path, branch, head: expectedTip } = tree;
    setPending(undefined);
    if (props.busy || worktreeBusy()) return;
    setWorktreeBusy(true);
    setKept({ path, why: "Removing…" });
    const id = request;
    const { repo, env } = props;
    try {
      const report = await commands.gitWorktreeRemove(repo, path, false, env, {
        branch,
        expectedTip,
        integrationRef,
      });
      if (id !== request) return;
      if (report.removed) {
        notifyRepositoryChanged(repo, env);
        setKept(undefined);
        await refresh(id, repo, env);
      } else setKept({ path, why: lossOf(report) });
    } catch (reason) {
      if (id === request) setKept({ path, why: String(reason) });
    } finally {
      setWorktreeBusy(false);
    }
  }

  return (
    <Popover
      label="Branches and worktrees"
      class="w-72 max-w-[calc(100vw-1rem)] gap-0 p-1.5"
      side={props.side}
      initialFocus="input"
      onOpen={load}
      trigger={({ id, open, toggle }) => (
        <button
          type="button"
          aria-haspopup="dialog"
          aria-expanded={open() ? "true" : "false"}
          aria-controls={open() ? id : undefined}
          aria-label={props.label}
          title={props.title ?? props.repo}
          disabled={props.busy}
          class={props.triggerClass}
          onClick={toggle}
        >
          {props.children}
        </button>
      )}
    >
      {(close) => {
        let list: HTMLUListElement | undefined;
        const pick = (row: Row) => {
          if (props.busy || worktreeBusy() || (row.path && !props.onOpen))
            return;
          if (row.kind !== "newTree") close();
          choose(row);
        };
        return (
          // biome-ignore lint/a11y/noStaticElementInteractions: Keep Escape inside this popup when focus is on one of its controls.
          <div
            class="contents"
            onKeyDown={(event) => {
              if (event.key !== "Escape") return;
              event.preventDefault();
              event.stopPropagation();
              close();
            }}
          >
            <input
              type="text"
              aria-label="Find or create a branch"
              placeholder="Find or create a branch"
              autocomplete="off"
              autocapitalize="off"
              spellcheck={false}
              class="w-full min-w-0 bg-transparent px-2 pt-1 pb-2 text-xs outline-none placeholder:text-muted-foreground"
              value={query()}
              onInput={(event) => {
                setQuery(event.currentTarget.value);
                setIndex(0);
              }}
              onKeyDown={(event) => {
                if (event.isComposing || !rows().length) return;
                const step = { ArrowDown: 1, ArrowUp: -1 }[event.key];
                if (event.key === "Enter") pick(rows()[at()]);
                else if (step) {
                  const next = (at() + step + rows().length) % rows().length;
                  setIndex(next);
                  list?.children[next]?.scrollIntoView?.({ block: "nearest" });
                } else return;
                event.preventDefault();
              }}
            />
            <Show when={pending()} keyed>
              {(tree) => (
                <RemoveWorktree
                  tree={tree}
                  branches={branches() ?? []}
                  cancel={() => setPending(undefined)}
                  confirm={(ref) => void remove(ref)}
                />
              )}
            </Show>
            <Show when={error()}>
              <p role="alert" class="px-2 py-1.5 text-xs text-destructive">
                {error()}
              </p>
            </Show>
            <Show when={!branches() && !error()}>
              <span class="px-2 py-1.5 text-muted-foreground">
                <Spinner class="size-3" />
              </span>
            </Show>
            <Show when={branches() && !rows().length && !error()}>
              <p class="px-2 py-2 text-xs text-muted-foreground">
                No branches found.
              </p>
            </Show>
            <ul
              ref={(element) => {
                list = element;
              }}
              class="max-h-80 overflow-x-hidden overflow-y-auto"
            >
              <For each={rows()} keyed={(row) => row.id}>
                {(row, place) => {
                  const why = () =>
                    row().path && kept()?.path === row().path
                      ? kept()?.why
                      : undefined;
                  const making = () => row().kind.startsWith("new");
                  return (
                    <li
                      data-active={place() === at() ? "" : undefined}
                      class="group flex items-center rounded-md pr-1 data-active:bg-foreground/[0.07]"
                      onPointerMove={() => setIndex(place())}
                    >
                      <button
                        type="button"
                        disabled={
                          props.busy ||
                          worktreeBusy() ||
                          (!!row().path && !props.onOpen)
                        }
                        aria-current={row().current ? "true" : undefined}
                        title={row().path ?? row().name}
                        class="flex min-w-0 flex-1 cursor-pointer items-center gap-2 px-2 py-1.5 text-left text-xs outline-none pointer-coarse:py-2"
                        onFocus={() => setIndex(place())}
                        onClick={() => pick(row())}
                      >
                        <Icon
                          icon={
                            making()
                              ? row().kind === "newTree"
                                ? FolderAddIcon
                                : Add01Icon
                              : row().path
                                ? Folder01Icon
                                : GitBranchIcon
                          }
                          size={14}
                          strokeWidth={1.75}
                          class="shrink-0 text-muted-foreground"
                        />
                        <span class="flex min-w-0 flex-1 flex-col">
                          <span class="truncate">
                            <Show when={making()}>
                              <span class="text-muted-foreground">
                                {row().kind === "newTree"
                                  ? "New worktree "
                                  : "New branch "}
                              </span>
                            </Show>
                            {row().name}
                          </span>
                          <Show when={row().path}>
                            <span
                              role={why() ? "status" : undefined}
                              class={
                                why()
                                  ? "text-[11px] text-attention"
                                  : "truncate text-[11px] text-muted-foreground"
                              }
                            >
                              {why() ?? row().path}
                            </span>
                          </Show>
                        </span>
                        <Show when={row().current}>
                          <Icon icon={Tick02Icon} size={14} strokeWidth={2} />
                        </Show>
                      </button>
                      <Show
                        when={canManageTrees() && row().path && !row().main}
                      >
                        <RowButton
                          label={`Remove worktree ${row().name}`}
                          icon={Delete02Icon}
                          disabled={props.busy || worktreeBusy()}
                          onClick={() => {
                            const path = row().path;
                            const tree = trees().find((t) => t.path === path);
                            if (tree?.branch && tree.head) setPending(tree);
                            else if (path)
                              setKept({
                                path,
                                why: "Kept: check out a branch and refresh first",
                              });
                          }}
                        />
                      </Show>
                      <Show
                        when={
                          row().kind === "branch" &&
                          !row().current &&
                          canManageTrees()
                        }
                      >
                        <RowButton
                          label={`Add worktree for ${row().name}`}
                          icon={FolderAddIcon}
                          disabled={props.busy || worktreeBusy()}
                          onClick={() => void addTree(row().name, true)}
                        />
                      </Show>
                    </li>
                  );
                }}
              </For>
            </ul>
            <Show
              when={props.onFollow || props.onPin || props.onOpenSourceControl}
            >
              <div class="mt-1 border-t border-border/50 px-1 pt-1 text-xs">
                <Show when={props.onPin}>
                  <PickerAction
                    onClick={() => {
                      close();
                      props.onPin?.(props.repo);
                    }}
                  >
                    Pin Repository
                  </PickerAction>
                </Show>
                <Show when={props.onFollow}>
                  <PickerAction
                    onClick={() => {
                      close();
                      props.onFollow?.();
                    }}
                  >
                    Follow Active Context
                  </PickerAction>
                </Show>
                <Show when={props.onOpenSourceControl}>
                  <PickerAction
                    onClick={() => {
                      close();
                      props.onOpenSourceControl?.();
                    }}
                  >
                    Open Source Control
                  </PickerAction>
                </Show>
              </div>
            </Show>
          </div>
        );
      }}
    </Popover>
  );
}

function RowButton(props: {
  label: string;
  icon: typeof Delete02Icon;
  disabled: boolean;
  onClick(): void;
}) {
  return (
    <button
      type="button"
      aria-label={props.label}
      title={props.label}
      disabled={props.disabled}
      class="flex size-7 shrink-0 cursor-pointer items-center justify-center rounded text-muted-foreground outline-none hover:bg-accent hover:text-foreground focus-visible:ring-1 focus-visible:ring-ring disabled:opacity-50"
      onClick={props.onClick}
    >
      <Icon icon={props.icon} size={14} strokeWidth={1.75} />
    </button>
  );
}

function PickerAction(props: { onClick(): void; children: Element }) {
  return (
    <button
      type="button"
      class="w-full rounded-md px-2 py-1.5 text-left hover:bg-accent focus-visible:bg-accent pointer-coarse:py-2"
      onClick={props.onClick}
    >
      {props.children}
    </button>
  );
}
