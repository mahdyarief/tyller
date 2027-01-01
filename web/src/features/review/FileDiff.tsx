import {
  commands,
  type FilePatch_Serialize,
  type PageFile_Serialize,
  type WorkspaceEnv,
} from "@/core/commands";
import { errorMessage } from "@/core/errorMessage";
import { useCoarsePointer } from "@/core/useNarrowViewport";
import { ImageDiff } from "@/features/git-diff/ImageDiff";
import { Button } from "@/ui/button";
import { Icon } from "@/ui/icon";
import { ScrollArea } from "@/ui/scroll-area";
import { VirtualList } from "@/ui/virtual-list/virtual-list";
import ArrowLeft01Icon from "@hugeicons/core-free-icons/ArrowLeft01Icon";
import { createEffect, createMemo, createSignal, Show } from "solid-js";
import {
  type DiffRow,
  type Draft,
  diffRows,
  type LineRow,
  lineNumber,
  shownText,
} from "./model";

const ROW = 18;

type LocalDiff = {
  root: string;
  workspace: WorkspaceEnv | null;
  from: string;
  to: string;
  busy: boolean;
  undone(hunk?: string): boolean;
  onUndo(hunk?: string): void;
  draftKey?: string;
  onComment(draft: Draft): void;
};
type RemoteDiff = { suppliedPatch: FilePatch_Serialize };

export function FileDiff(
  props: (LocalDiff | RemoteDiff) & {
    file: PageFile_Serialize;
    onBack(): void;
  },
) {
  const local = () => ("suppliedPatch" in props ? undefined : props);
  const [loaded, setPatch] = createSignal<FilePatch_Serialize>();
  const patch = () =>
    "suppliedPatch" in props ? props.suppliedPatch : loaded();
  const [error, setError] = createSignal<string>();
  const [attempt, setAttempt] = createSignal(0);
  const coarse = useCoarsePointer();
  const wanted = createMemo(
    () => {
      const source = local();
      return {
        source: source && {
          root: source.root,
          workspace: source.workspace,
          from: source.from,
          to: source.to,
        },
        path: props.file.path,
        oldPath: props.file.oldPath,
        attempt: attempt(),
      };
    },
    { equals: (a, b) => JSON.stringify(a) === JSON.stringify(b) },
  );
  createEffect(wanted, ({ source, path, oldPath }) => {
    if (!source) return;
    const { root, workspace, from, to } = source;
    let current = true;
    setError(undefined);
    // The same file at a later moment stays up until its new text is here.
    setPatch((shown) => (shown?.path === path ? shown : undefined));
    void commands
      .reviewFiles(root, from, to, [{ path, oldPath }], true, workspace)
      .then(
        ([result]) => {
          if (current)
            setPatch(result ?? { path, hunks: [], truncated: false });
        },
        (cause) => {
          if (current) setError(errorMessage(cause));
        },
      );
    return () => {
      current = false;
    };
  });
  const rows = createMemo(() => diffRows(patch()?.hunks ?? []));
  const images = () =>
    props.file.symlink || props.file.submodule ? undefined : patch()?.images;
  const noText = () => {
    const { binary, submodule, symlink } = props.file;
    if (submodule) return "A submodule changed.";
    if (binary) return "This file is not text, so its content is not shown.";
    if (symlink) return "A link changed.";
    return "No text changed in this file.";
  };
  const comment = (row: LineRow) =>
    local()?.onComment({ path: props.file.path, key: row.key, line: row.line });

  function Line(line: { row: LineRow }) {
    const kind = () => line.row.line.kind;
    const chosen = () => local()?.draftKey === line.row.key;
    return (
      // biome-ignore lint/a11y/noStaticElementInteractions lint/a11y/useKeyWithClickEvents: The line number is the same action as a button.
      <div
        data-line={line.row.key}
        class={[
          "flex w-full font-mono text-[11px] leading-[18px]",
          kind() === "add" &&
            "bg-emerald-500/10 text-emerald-700 dark:text-emerald-400",
          kind() === "remove" &&
            "bg-rose-500/10 text-rose-700 dark:text-rose-400",
          chosen() && "outline -outline-offset-1 outline-ring",
        ]}
        onClick={() => {
          if (local() && coarse() && !getSelection()?.toString())
            comment(line.row);
        }}
      >
        <Show
          when={local()}
          fallback={
            <span class="w-11 shrink-0 select-none pr-2 text-right tabular-nums text-muted-foreground">
              {lineNumber(line.row.line)}
            </span>
          }
        >
          <button
            type="button"
            class="flex w-11 shrink-0 cursor-pointer items-start justify-end select-none self-stretch pr-2 tabular-nums text-muted-foreground outline-none hover:bg-foreground/10 hover:text-foreground focus-visible:bg-foreground/10 focus-visible:text-foreground"
            aria-label={`Comment on ${kind() === "remove" ? "removed " : ""}line ${lineNumber(line.row.line)}`}
            title="Comment on this line"
            onClick={(event) => {
              event.stopPropagation();
              comment(line.row);
            }}
          >
            {lineNumber(line.row.line)}
          </button>
        </Show>
        <span class="w-3 shrink-0 select-none" aria-hidden="true">
          {kind() === "add" ? "+" : kind() === "remove" ? "−" : ""}
        </span>
        <span class="min-w-0 flex-1 select-text whitespace-pre-wrap break-all pr-2">
          {shownText(line.row.line.text)}
          <Show when={line.row.line.noNewline}>
            <span class="select-none text-muted-foreground">
              {" "}
              (no line break at the end)
            </span>
          </Show>
        </span>
      </div>
    );
  }

  return (
    <div class="flex min-h-0 flex-1 flex-col">
      <div class="flex h-8 shrink-0 items-center gap-2 border-b border-border/40 pl-3 pr-2">
        <Button
          size="icon-xs"
          variant="ghost"
          class={local() ? "-ml-1.5 @lg:hidden" : "-ml-1.5"}
          aria-label="Back to the list"
          data-review-back
          onClick={props.onBack}
        >
          <Icon icon={ArrowLeft01Icon} size={14} />
        </Button>
        <span
          class="min-w-0 flex-1 truncate font-mono text-[11px] text-muted-foreground"
          title={props.file.path}
        >
          {props.file.path}
        </span>
        <Counts file={props.file} />
        <Show when={local()}>
          {(source) => (
            <UndoButton
              label="Undo file"
              undone={source().undone()}
              disabled={source().busy || props.file.conflict}
              onClick={() => source().onUndo()}
            />
          )}
        </Show>
      </div>
      <Show when={error()}>
        {(text) => (
          <div class="flex flex-1 flex-col items-center justify-center gap-2 p-4 text-xs">
            <p role="alert" class="break-words text-destructive">
              {text()}
            </p>
            <Button
              size="sm"
              variant="outline"
              onClick={() => setAttempt((value) => value + 1)}
            >
              Retry
            </Button>
          </div>
        )}
      </Show>
      <Show when={!error()}>
        <Show
          when={rows().length}
          fallback={
            <Show
              when={images()}
              fallback={
                <p class="p-4 text-center text-xs text-muted-foreground">
                  {patch()?.truncated
                    ? "GitHub did not include this patch."
                    : patch()
                      ? noText()
                      : "Loading changes…"}
                </p>
              }
            >
              {(sides) => (
                <ScrollArea class="min-h-0 flex-1">
                  <ImageDiff images={sides()} path={props.file.path} />
                </ScrollArea>
              )}
            </Show>
          }
        >
          <VirtualList
            class="min-h-0 flex-1 overflow-x-hidden outline-none"
            role="region"
            aria-label={`Changes in ${props.file.path}`}
            tabindex={0}
            items={rows()}
            getKey={(row) => row.key}
            rowHeight={(row) => (row.kind === "hunk" ? 28 : ROW)}
            measure
          >
            {(row: DiffRow) =>
              row.kind === "line" ? (
                <Line row={row} />
              ) : (
                <div class="flex h-7 items-center gap-2 border-y border-border/40 bg-muted/55 pl-3 pr-2">
                  <code class="min-w-0 flex-1 truncate text-[11px] text-muted-foreground">
                    {row.hunk.header}
                  </code>
                  <Show when={local()}>
                    {(source) => (
                      <UndoButton
                        label="Undo"
                        title="Undo this piece"
                        undone={source().undone(row.hunk.id)}
                        disabled={source().busy || props.file.conflict}
                        onClick={() => source().onUndo(row.hunk.id)}
                      />
                    )}
                  </Show>
                </div>
              )
            }
          </VirtualList>
          <Show when={patch()?.truncated}>
            <p class="shrink-0 border-t border-border/40 px-3 py-1.5 text-[11px] text-muted-foreground">
              This change is very long. Only its first part is shown.
            </p>
          </Show>
        </Show>
      </Show>
    </div>
  );
}

export function Counts(props: { file: PageFile_Serialize }) {
  return (
    <Show when={!props.file.binary && !props.file.submodule}>
      <span class="flex shrink-0 gap-1.5 text-[10.5px] tabular-nums">
        <Show when={props.file.added}>
          <span class="text-emerald-700 dark:text-emerald-400">
            +{props.file.added}
          </span>
        </Show>
        <Show when={props.file.removed}>
          <span class="text-rose-700 dark:text-rose-400">
            −{props.file.removed}
          </span>
        </Show>
      </span>
    </Show>
  );
}

function UndoButton(props: {
  label: string;
  title?: string;
  undone: boolean;
  disabled: boolean;
  onClick(): void;
}) {
  return (
    <Show
      when={!props.undone}
      fallback={
        <span class="shrink-0 px-2.5 text-xs text-muted-foreground">
          Undone
        </span>
      }
    >
      <Button
        size="xs"
        variant="ghost"
        title={props.title}
        disabled={props.disabled}
        onClick={props.onClick}
      >
        {props.label}
      </Button>
    </Show>
  );
}
