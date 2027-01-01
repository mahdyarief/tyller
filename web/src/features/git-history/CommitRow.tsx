import type { GitLogEntry, GraphRow } from "@/core/commands";
import { cn } from "@/core/utils";
import { Icon } from "@/ui/icon";
import { File02Icon } from "@hugeicons/core-free-icons";
import { Show } from "solid-js";
import {
  authorInitials,
  authorTint,
  compactDate,
  highlight,
} from "./GitHistoryPresentation";
import { GraphRail } from "./GraphRail";

type CommitRowProps = {
  commit: GitLogEntry;
  query: string;
  active: boolean;
  graphRow: GraphRow | null;
  railWidth: number;
  rowHeight: number;
  /** Without columns a row has two lines: the subject, then the rest. */
  gridTemplate?: string;
  onClick: (
    sha: string,
    event: MouseEvent & { currentTarget: HTMLButtonElement },
  ) => void;
};

const NARROW_RAIL_PX = 64;

export function CommitRow(props: CommitRowProps) {
  const commit = () => props.commit;
  const rail = () => (
    <Show when={props.graphRow}>
      {(row) => (
        <GraphRail
          row={row()}
          rowHeight={props.rowHeight}
          width={props.railWidth}
          active={props.active}
        />
      )}
    </Show>
  );
  const subject = () => (
    <span
      class={cn(
        "min-w-0 truncate text-[12px] leading-tight",
        props.active
          ? "font-semibold text-foreground"
          : "font-medium text-foreground/95",
      )}
    >
      {commit().subject ? (
        highlight(commit().subject, props.query)
      ) : (
        <span class="text-muted-foreground">(no subject)</span>
      )}
    </span>
  );
  return (
    <button
      type="button"
      aria-haspopup="dialog"
      aria-expanded={props.active ? "true" : "false"}
      onClick={(event) => props.onClick(commit().sha, event)}
      class={cn(
        "group relative h-full w-full cursor-pointer items-center border-l-2 border-transparent pr-3 text-left transition-colors",
        props.gridTemplate ? "grid gap-3" : "flex gap-2",
        props.active
          ? "border-l-primary/70 bg-accent/45"
          : "hover:bg-accent/25",
      )}
      style={{ "grid-template-columns": props.gridTemplate }}
    >
      <Show
        when={props.gridTemplate}
        fallback={
          <>
            <div
              class="shrink-0 overflow-hidden pl-1"
              style={{ width: `${Math.min(props.railWidth, NARROW_RAIL_PX)}px` }}
            >
              {rail()}
            </div>
            <div class="flex min-w-0 flex-1 flex-col gap-1">
              {subject()}
              <span class="flex min-w-0 items-center gap-2 font-mono text-[11px] tabular-nums text-muted-foreground">
                <span class="shrink-0">{compactDate(commit().timestampSecs)}</span>
                <span class="min-w-0 truncate">
                  {commit().author
                    ? highlight(commit().author, props.query)
                    : "Unknown"}
                </span>
                <span class="ml-auto shrink-0">{commit().shortSha}</span>
                <Changes commit={commit()} />
              </span>
            </div>
          </>
        }
      >
        <div class="flex items-center justify-start pl-1">{rail()}</div>
        <span class="pl-px font-mono text-[10.5px] tabular-nums text-muted-foreground">
          {commit().shortSha}
        </span>
        {subject()}
        <span aria-hidden="true" />
        <Author commit={commit()} query={props.query} />
        <span class="text-right font-mono text-[10.5px] tabular-nums text-muted-foreground">
          {compactDate(commit().timestampSecs)}
        </span>
        <span class="flex min-w-0 items-center justify-end gap-1.5 font-mono text-[10px] tabular-nums">
          <Show when={commit().filesChanged > 0}>
            <span
              class="inline-flex items-center gap-1 text-muted-foreground"
              title={`${commit().filesChanged} ${commit().filesChanged === 1 ? "file" : "files"} changed`}
            >
              <Icon
                icon={File02Icon}
                size={10.5}
                strokeWidth={1.7}
                class="opacity-70"
              />
              <span class="font-medium">{commit().filesChanged}</span>
            </span>
          </Show>
          <Changes commit={commit()} />
          <Show
            when={
              !commit().filesChanged &&
              !commit().insertions &&
              !commit().deletions
            }
          >
            <span class="text-muted-foreground">—</span>
          </Show>
        </span>
      </Show>
    </button>
  );
}

function Author(props: { commit: GitLogEntry; query: string }) {
  const key = () => props.commit.authorEmail || props.commit.author;
  return (
    <span
      class="ml-2 inline-flex h-[18px] max-w-full min-w-0 items-center gap-1.5 justify-self-start self-center overflow-hidden rounded-md bg-foreground/6 pl-1 pr-1.5 text-[10.5px] font-medium text-foreground/85"
      title={key()}
    >
      <span
        class="inline-flex size-3.5 shrink-0 items-center justify-center rounded-[3px] font-mono text-[8.5px] font-bold uppercase tabular-nums text-background"
        style={{ "background-color": authorTint(key()) }}
      >
        {authorInitials(props.commit.author)}
      </span>
      <span class="min-w-0 truncate">
        {props.commit.author
          ? highlight(props.commit.author, props.query)
          : "Unknown"}
      </span>
    </span>
  );
}

function Changes(props: { commit: GitLogEntry }) {
  return (
    <Show when={props.commit.insertions + props.commit.deletions > 0}>
      <span class="inline-flex shrink-0 items-center gap-1">
        <Show when={props.commit.insertions > 0}>
          <span class="font-semibold text-emerald-700 dark:text-emerald-400">
            +{props.commit.insertions}
          </span>
        </Show>
        <Show when={props.commit.deletions > 0}>
          <span class="font-semibold text-rose-700 dark:text-rose-400">
            −{props.commit.deletions}
          </span>
        </Show>
      </span>
    </Show>
  );
}
