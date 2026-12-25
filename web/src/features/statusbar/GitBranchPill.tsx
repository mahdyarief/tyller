import type { ScmSummary_Serialize, WorkspaceEnv } from "@/core/commands";
import { notifyRepositoryChanged } from "@/core/gitChanges";
import { Icon } from "@/ui/Icon";
import {
  gitBranchTitle,
  gitBranchView,
  gitWorkspaceKey,
} from "./lib/gitBranch";
import {
  ArrowDown01Icon,
  ArrowUp01Icon,
  GitBranchIcon,
} from "@hugeicons/core-free-icons";
import { createMemo, createSignal, lazy, Loading, Show } from "solid-js";

const BranchPicker = lazy(
  () => import("@/features/source-control/BranchPicker"),
  { export: "BranchPicker" },
);

/**
 * The repository's branch in the status bar. Clicking it switches to another
 * branch or creates one from HEAD.
 */
export function GitBranchPill(props: {
  summary?: ScmSummary_Serialize | null;
  workspace?: WorkspaceEnv | null;
  onError?(error: unknown): void;
  /** Remote /app/: label only, no popover and no branch commands (§7.3). */
  readOnly?: boolean;
  onOpenSourceControl?(): void;
}) {
  const view = createMemo(() => {
    const s = props.summary;
    return s ? gitBranchView(s) : null;
  });
  const [busy, setBusy] = createSignal(false);
  let mutating = false;
  async function mutate(
    _label: string,
    perform: (repo: string, env: WorkspaceEnv | null) => Promise<string>,
  ) {
    const root = view()?.repoRoot;
    if (!root || mutating) return;
    const env = props.workspace ?? null;
    mutating = true;
    setBusy(true);
    try {
      await perform(root, env);
    } catch (error) {
      props.onError?.(error);
    } finally {
      mutating = false;
      setBusy(false);
      notifyRepositoryChanged(root, env);
    }
  }
  const label = (v: NonNullable<ReturnType<typeof gitBranchView>>) => (
    <>
      <Icon icon={GitBranchIcon} size={12} />
      <span class="max-w-28 truncate font-medium">{v.label}</span>
      <Show when={v.changed === null}>
        <span class="text-[10px]">…</span>
      </Show>
      <Show when={(v.changed ?? 0) > 0}>
        <span title="Working tree has changes">*</span>
      </Show>
      <Show when={v.ahead === null || v.behind === null}>
        <span class="text-[10px] opacity-70">sync ?</span>
      </Show>
      <Show when={v.ahead !== null && (v.ahead ?? 0) > 0}>
        <span class="flex items-center text-[10px]">
          <Icon icon={ArrowUp01Icon} size={9} />
          {v.ahead}
        </span>
      </Show>
      <Show when={v.behind !== null && (v.behind ?? 0) > 0}>
        <span class="flex items-center text-[10px]">
          <Icon icon={ArrowDown01Icon} size={9} />
          {v.behind}
        </span>
      </Show>
      <Show when={v.detached}>
        <span class="rounded bg-muted px-1 text-[9px] uppercase">detached</span>
      </Show>
    </>
  );
  const plain = (v: NonNullable<ReturnType<typeof gitBranchView>>) => (
    <span
      role="img"
      aria-label="Git branch"
      title={gitBranchTitle(v)}
      class="flex h-6 shrink-0 items-center gap-1 rounded-md px-1.5 text-[11px] text-muted-foreground"
    >
      {label(v)}
    </span>
  );

  return (
    <Show when={view()} fallback={null}>
      {(v) => (
        <Show when={!props.readOnly} fallback={plain(v())}>
          <Show
            when={
              v().repoRoot &&
              `${gitWorkspaceKey(props.workspace)}\0${v().repoRoot}`
            }
            keyed
          >
            {(key) => (
              <Loading fallback={plain(v())}>
                <BranchPicker
                  repo={key.slice(key.indexOf("\0") + 1)}
                  env={props.workspace ?? null}
                  busy={busy()}
                  mutate={mutate}
                  label="Git branch"
                  title={gitBranchTitle(v())}
                  side="top"
                  triggerClass="flex h-6 min-w-0 shrink-0 cursor-pointer items-center gap-1 rounded-md px-1.5 text-[11px] text-muted-foreground hover:bg-accent hover:text-foreground"
                  onOpenSourceControl={props.onOpenSourceControl}
                >
                  {label(v())}
                </BranchPicker>
              </Loading>
            )}
          </Show>
        </Show>
      )}
    </Show>
  );
}
