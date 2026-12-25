import { listenPreview } from "@/features/control/preview";
import { commands, type Settings_Serialize } from "@/core/commands";
import { parentDir } from "@/core/pathParent";
import { IS_WINDOWS } from "@/core/platform";
import { useTopic } from "@/core/state";
import { isMarkdownPath, isMermaidPath } from "@/core/utils";
import { CodeEditor, SYNTAX_MAX_BYTES } from "@/features/editor/CodeEditor";
import type {
  createFileDocument,
  DocumentConflict,
  DocumentState,
} from "@/features/editor/document";
import { useEditorPreferences } from "@/features/editor/editorPreferences";
import {
  buildFormatterCommand,
  resolveFormatter,
} from "@/features/editor/formatterConfig";
import {
  clearDiagnostics,
  type DiagnosticItem,
  publishDiagnostics,
} from "@/features/editor/lib/diagnosticsStore";
import { createEditorLsp } from "@/features/lsp";
import {
  pendingSplitLine,
  pendingSplitTabs,
  splitTabs,
  mermaidView,
  rememberMermaidView,
  type MermaidMode,
} from "@/features/preview/splitIntent";
import { Icon } from "@/ui/Icon";
import { CodeIcon, Flowchart01Icon, LayoutTwoColumnIcon, ViewIcon } from "@hugeicons/core-free-icons";
import { Button } from "@/ui/button";
import { lazy } from "solid-js";

const mermaidViews = [
  { mode: "rendered", label: "Preview", icon: ViewIcon, hint: "View the rendered diagram" },
  { mode: "split", label: "Split", icon: LayoutTwoColumnIcon, hint: "Edit Mermaid code alongside the live preview" },
  { mode: "raw", label: "Source", icon: CodeIcon, hint: "Edit Mermaid code" },
  { mode: "visual", label: "Visual", icon: Flowchart01Icon, hint: "Edit flowchart nodes and connections" },
] as const;

const MermaidBuilder = lazy(() => import("@/features/diagram/MermaidBuilder"));
const DiagramEditor = lazy(() => import("@/features/diagram/DiagramEditor"));

const LazyImagePreview = lazy(() => import("./ImagePreview"), {
  export: "ImagePreview",
});

import { LiveMarkdownPreview } from "@/features/markdown/MarkdownSourcePreview";
import { Dialog } from "@/ui/dialog";
import { Input } from "@/ui/input";
import { MarkdownViewToggle } from "@/ui/MarkdownViewToggle";

const LazyMermaidPreview = lazy(
  () => import("@/features/markdown/MermaidPreview"),
  {
    export: "MermaidPreview",
  },
);

import { CsvPreview } from "@/features/editor/CsvPreview";
import { HtmlPreview } from "@/features/editor/HtmlPreview";
import { delimitedTextKind } from "@/features/editor/lib/csvPreview";
import { toast } from "@/ui/toast";
import { startCompletion } from "@codemirror/autocomplete";
import { isolateHistory, redo, undo } from "@codemirror/commands";
import {
  diagnosticCount,
  forEachDiagnostic,
  setDiagnosticsEffect,
} from "@codemirror/lint";
import {
  findNext,
  findPrevious,
  getSearchQuery,
  openSearchPanel,
  SearchQuery,
  setSearchQuery,
} from "@codemirror/search";
import { selectionReader } from "@/features/control/workspaceTools";
import { EditorView } from "@codemirror/view";
import {
  createEffect,
  createMemo,
  createSignal,
  onCleanup,
  onSettled,
  untrack,
  Show,
} from "solid-js";
import type {
  FilePaneProps,
  PendingJump,
  TextPaneRuntime,
} from "./filePaneTypes";

type TextFileProps = FilePaneProps & {
  text: Extract<DocumentState, { kind: "text" }>;
  dirty: boolean;
  conflict: DocumentConflict | null;
  document(): ReturnType<typeof createFileDocument> | undefined;
  takePendingJump(): PendingJump | undefined;
  deferJump(line: number, column?: number, focus?: boolean): void;
  bindTextRuntime(runtime: TextPaneRuntime): () => void;
  reportError(error: unknown): void;
};

function formatBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  return `${(n / 1024 / 1024).toFixed(1)} MB`;
}

export function TextFilePane(props: TextFileProps) {
  const prefs = useTopic("settings") as { value?: Settings_Serialize };
  const preferences = useEditorPreferences();
  const [langId, setLangId] = createSignal<string | null>(null);
  const [savingAs, setSavingAs] = createSignal(false);
  const [copyError, setCopyError] = createSignal("");
  const [diagnostics, setDiagnostics] = createSignal({
    errors: 0,
    warnings: 0,
  });
  // One buffer for raw/split: CodeEditor stays mounted (undo stack, scroll,
  // selection, dirty) while the live preview renders from it in split mode.
  const [buffer, setBuffer] = createSignal(untrack(() => props.text.content));
  const [split, setSplit] = createSignal(
    splitTabs.has(props.tab.id) || pendingSplitTabs.has(props.tab.id),
  );
  const [htmlRaw, setHtmlRaw] = createSignal(false);
  const [csvRaw, setCsvRaw] = createSignal(false);
  let toolbarHost: HTMLDivElement | undefined;
  const [diagramRaw, setDiagramRaw] = createSignal(false);
  const diagram = () => /\.diag$/i.test(path());
  const [svgRaw, setSvgRaw] = createSignal(false);
  const [mermaidMode, setMermaidMode] = createSignal<MermaidMode>(
    untrack(() => mermaidView(props.tab.id, props.tab.path)),
  );
  function selectMermaidMode(mode: MermaidMode) {
    setMermaidMode(mode);
    rememberMermaidView(props.tab.id, path(), mode);
  }
  const mermaidSplit = () => isMermaidPath(path()) && mermaidMode() === "split";
  const visual = () => mermaidMode() === "visual";
  const [syncLine, setSyncLine] = createSignal<number | null>(null);
  const path = () => props.tab.path;
  const diagnosticScope = () => props.spaceId && props.workspace?.kind === "local"
    ? { spaceId: props.spaceId, tabId: props.tab.id, host: "local" }
    : undefined;
  createEffect(() => [path(),diagnosticScope()] as const, ([file,scope]) => {
    return () => clearDiagnostics(file,scope);
  });
  onCleanup(listenPreview(props.tab.id,path,(split)=>{
    if(isMermaidPath(path())) selectMermaidMode(split?"split":"rendered");
    else if (/\.(?:md|markdown)$/i.test(path())) setSplit(split);
    else setHtmlRaw(false);
  }));
  // Adopt clean reloads, keeping any draft during a retarget.
  createEffect(
    () => [path(), props.text.content] as const,
    ([, content]) => {
      if (!untrack(() => props.dirty)) setBuffer(content);
    },
  );
  createEffect(path, (currentPath) => {
    if (pendingSplitTabs.has(props.tab.id)) {
      setSplit(true);
      splitTabs.add(props.tab.id);
      pendingSplitTabs.delete(props.tab.id);
    } else {
      setSplit(splitTabs.has(props.tab.id));
    }
    const pendingLine = pendingSplitLine.get(props.tab.id);
    if (pendingLine !== undefined) {
      pendingSplitLine.delete(props.tab.id);
      props.deferJump(pendingLine, undefined, false);
    }
    setHtmlRaw(false);
    setCsvRaw(false);
    setDiagramRaw(false);
    setSvgRaw(false);
    setMermaidMode(mermaidView(props.tab.id, currentPath));
    setSyncLine(null);
  });
  const name = () => path().split(/[\\/]/).pop() ?? path();
  const dirty = () => props.dirty;
  const conflict = () => props.conflict;
  const reportError = (error: unknown) => props.reportError(error);
  const lsp = createEditorLsp(() => ({
    tabId: props.tab.id,
    path: path(),
    langId: langId(),
    ready: props.text.size <= SYNTAX_MAX_BYTES,
    environment: props.workspace,
    settings: prefs.value,
    navigate: (target, line, column) =>
      void props.onOpenFile?.(target, line, column),
  }));
  let view: EditorView | null = null;
  let copySubmitting = false;
  let writtenCopy: string | undefined;
  let saveTask:
    | { file: ReturnType<typeof createFileDocument>; task: Promise<void> }
    | undefined;

  createEffect(path, () => {
    setSavingAs(false);
    writtenCopy = undefined;
  });
  onSettled(() => {
    const releaseCapabilities = props.bindTextRuntime({
      autoSaveDelay: () =>
        prefs.value?.editorAutoSave ? prefs.value.editorAutoSaveDelay : null,
      saved: lsp.saved,
      capabilities: {
        search: {
          kind: "editor",
          setQuery(query) {
            updateQuery(query);
            if (view && query) findNext(view);
          },
          clearQuery: () => updateQuery(""),
          findNext(query) {
            updateQuery(query);
            if (view) findNext(view);
          },
          findPrevious(query) {
            updateQuery(query);
            if (view) findPrevious(view);
          },
          focus: () => view?.focus(),
        },
        selection: () => {
          if (!view) return null;
          const { from, to } = view.state.selection.main;
          return from === to ? null : view.state.sliceDoc(from, to);
        },
        openSearch: () => {
          if (isMermaidPath(path())) {
            selectMermaidMode("raw");
          }
          if (diagram()) setDiagramRaw(true);
          if (view) openSearchPanel(view);
        },
        undo: () => {
          if (view) undo(view);
        },
        redo: () => {
          if (view) redo(view);
        },
        save: () => save(),
        saveAs: () => {
          if (props.onOpenFile) {
            writtenCopy = undefined;
            setCopyError("");
            setSavingAs(true);
          }
        },
        jumpTo,
        focus: () => view?.focus(),
        diagnostics,
        codeComplete: () => {
          view?.focus();
          if (view) startCompletion(view);
        },
      },
    });
    return releaseCapabilities;
  });

  function updateQuery(query: string) {
    if (view && getSearchQuery(view.state).search !== query)
      view.dispatch({
        effects: setSearchQuery.of(new SearchQuery({ search: query })),
      });
  }

  function jumpTo(line: number, column?: number, focus = true) {
    if (!view) {
      props.deferJump(line, column, focus);
      return;
    }
    props.takePendingJump();
    const row = view.state.doc.line(
      Math.max(1, Math.min(line, view.state.doc.lines)),
    );
    const anchor =
      row.from + Math.max(0, Math.min((column ?? 1) - 1, row.length));
    view.dispatch({
      selection: { anchor },
      effects: EditorView.scrollIntoView(anchor, { y: "center" }),
    });
    if (focus && props.visible) view.focus();
  }

  createEffect(
    () => props.visible,
    (visible) => {
      if (!visible) setSavingAs(false);
      else if (untrack(() => props.active) !== false) view?.focus();
    },
  );

  function syncFromEditor() {
    if (!view) return;
    const line = view.state.doc.lineAt(view.state.selection.main.head).number;
    setSyncLine(line);
  }

  onCleanup(selectionReader(props.tab.id,()=>{
    if (!props.visible || !view) return;
    const state=view.state;
    const {from,to}=state.selection.main;
    if (from===to||to-from>8192) return;
    return {version:state,text:state.sliceDoc(from,to)};
  }));

  function viewChanged(next: EditorView | null) {
    view = next;
    if (!next) {
      setDiagnostics({ errors: 0, warnings: 0 });
      clearDiagnostics(path(),diagnosticScope());
    }
    if (!next) return;
    const pendingJump = props.takePendingJump();
    if (pendingJump)
      jumpTo(pendingJump.line, pendingJump.column, pendingJump.focus);
    else if (props.visible && props.active !== false) next.focus();
  }

  const diagnosticCounts = EditorView.updateListener.of((update) => {
    if (
      diagnosticCount(update.startState) === diagnosticCount(update.state) &&
      !update.transactions.some((transaction) =>
        transaction.effects.some((effect) => effect.is(setDiagnosticsEffect)),
      )
    )
      return;
    let errors = 0;
    let warnings = 0;
    const items: DiagnosticItem[] = [];
    const doc = update.state.doc;
    forEachDiagnostic(update.state, (diagnostic, from) => {
      if (diagnostic.severity === "error") errors++;
      if (diagnostic.severity === "warning") warnings++;
      const line = doc.lineAt(Math.min(from, doc.length));
      items.push({
        severity:
          diagnostic.severity === "error" || diagnostic.severity === "warning"
            ? diagnostic.severity
            : "info",
        message: diagnostic.message,
        line: line.number,
        column: from - line.from + 1,
      });
    });
    publishDiagnostics(path(), items,diagnosticScope());
    setDiagnostics((old) =>
      old.errors === errors && old.warnings === warnings
        ? old
        : { errors, warnings },
    );
  });

  const editorExtension = createMemo(() => {
    const base = [diagnosticCounts, lsp.extension() ?? []];
    if (!isMarkdownPath(path()) || !split()) return base;
    return [
      ...base,
      EditorView.updateListener.of((update) => {
        if (update.selectionSet || update.docChanged) syncFromEditor();
      }),
    ];
  });

  function save(overwrite = false) {
    const file = props.document();
    if (!file) return Promise.resolve();
    const source = path();
    const environment = props.workspace ?? null;
    if (saveTask?.file === file) return saveTask.task;
    const task = (async () => {
      file.cancelAutosave();
      const settings = prefs.value;
      const formatter =
        !overwrite && settings?.editorFormatOnSave
          ? resolveFormatter(langId(), settings)
          : undefined;
      if (view && formatter === "lsp") {
        try {
          const result = await lsp.format(view);
          if (result === "unsupported")
            toast.warning("Format on save skipped", {
              id: `format-unsupported:${path()}`,
              description: "No language server formatter is available.",
            });
        } catch (error) {
          toast.error("Language server format failed", {
            description: String(error),
          });
        }
      }
      if (props.document() !== file) return;
      await file.save(
        overwrite,
        formatter && formatter !== "lsp"
          ? async () => {
              const command = buildFormatterCommand(
                formatter,
                source,
                settings?.editorCustomFormatCommand ?? "",
              );
              try {
                if (!command)
                  throw new Error(
                    "No custom format command configured in Settings.",
                  );
                const result = await commands.shellRunCommand(
                  command,
                  parentDir(source, IS_WINDOWS && environment?.kind !== "wsl"),
                  20,
                  environment,
                );
                if (result.timed_out) throw new Error(`${formatter} timed out`);
                if (result.exit_code !== 0)
                  throw new Error(
                    result.stderr.trim().slice(-300) || `${formatter} failed`,
                  );
              } catch (error) {
                toast.error(`${formatter} format failed`, {
                  description: String(error),
                });
              }
            }
          : undefined,
      );
    })()
      .catch(reportError)
      .finally(() => {
        if (saveTask?.file === file) saveTask = undefined;
      });
    saveTask = { file, task };
    return task;
  }

  async function saveCopy(event: SubmitEvent) {
    event.preventDefault();
    const file = props.document();
    if (!file || copySubmitting) return;
    const form = event.currentTarget as HTMLFormElement;
    const name = new FormData(form).get("filename")?.toString().trim();
    const root = props.workspaceRoot;
    if (
      !root ||
      !name ||
      name
        .split(/[\\/]/)
        .some((part) => !part || part === ".." || part === ".") ||
      /[:\\]/.test(name)
    ) {
      setCopyError("Enter a file path relative to the workspace root.");
      return;
    }
    const target = `${root.replace(/[/\\]+$/, "")}/${name}`;
    copySubmitting = true;
    try {
      if (writtenCopy !== target) {
        if (!(await file.saveAs(target))) return;
        writtenCopy = target;
      }
      if (file !== props.document()) return;
      if (props.visible) await props.onOpenFile?.(target);
      setSavingAs(false);
    } catch (error) {
      setCopyError(String(error));
    } finally {
      copySubmitting = false;
    }
  }

  return (
    <div class="relative flex h-full min-h-0 flex-col zoom-exempt @container/file">
      <Show when={isMarkdownPath(path())}>
        <div class="flex items-center">
          <MarkdownViewToggle
            mode={split() ? "split" : "raw"}
            split
            onChange={(mode) => {
              if (mode === "rendered") {
                pendingSplitTabs.delete(props.tab.id);
                splitTabs.delete(props.tab.id);
                void commands
                  .workspaceCommand({
                    kind: "setMarkdownView",
                    tabId: props.tab.id,
                    rendered: true,
                  })
                  .catch(reportError);
                return;
              }
              if (mode === "raw") {
                pendingSplitTabs.delete(props.tab.id);
                splitTabs.delete(props.tab.id);
              }
              if (mode === "split") {
                splitTabs.add(props.tab.id);
                syncFromEditor();
              }
              setSplit(mode === "split");
            }}
          />
        </div>
      </Show>
      <Show when={isMermaidPath(path())}>
        <div class="flex h-9 shrink-0 items-center gap-1 overflow-x-auto border-b border-koma-border bg-koma-panel px-1 text-xs">
          <div role="toolbar" aria-label="Mermaid views" class="flex shrink-0 items-center gap-0.5">
            {mermaidViews.map(({ mode, label, icon, hint }) => (
              <button
                type="button"
                aria-label={label}
                title={hint}
                aria-pressed={mermaidMode() === mode ? "true" : "false"}
                class="flex h-7 min-w-7 items-center justify-center gap-1.5 rounded-md px-1.5 text-koma-dim hover:bg-koma-hover hover:text-koma-fg focus-visible:outline-koma-accent aria-pressed:bg-koma-active aria-pressed:text-koma-accent"
                onClick={() => selectMermaidMode(mode)}
              >
                <Icon icon={icon} size={15} strokeWidth={1.7} aria-hidden="true" />
                <span class={mode === "split" ? "" : "hidden @min-[520px]/file:inline"}>{label}</span>
              </button>
            ))}
          </div>
          <div ref={toolbarHost} class="ml-auto shrink-0 empty:hidden" />
        </div>
      </Show>
      <Show when={/\.html?$/i.test(path())}>
        <div class="flex items-center">
          <MarkdownViewToggle
            mode={htmlRaw() ? "raw" : "rendered"}
            onChange={(mode) => setHtmlRaw(mode === "raw")}
          />
        </div>
      </Show>

      <Show when={/\.svg$/i.test(path())}>
        <div class="flex items-center">
          <MarkdownViewToggle
            mode={svgRaw() ? "raw" : "rendered"}
            onChange={(mode) => setSvgRaw(mode === "raw")}
          />
        </div>
      </Show>
      <Show when={conflict()}>
        {(reason) => (
          <div
            role="status"
            class="flex flex-wrap items-center gap-2 border-b border-border px-3 py-1 text-xs"
          >
            <span class="mr-auto">
              {reason() === "changed"
                ? "File changed on disk"
                : "File is unavailable on disk"}
            </span>
            <Button
              size="xs"
              variant="ghost"
              onClick={() => void props.document()?.load(true)}
            >
              Reload from disk
            </Button>
            <Show when={dirty()}>
              <Button
                size="xs"
                variant="outline"
                onClick={() => void save(true)}
              >
                Overwrite
              </Button>
            </Show>
          </div>
        )}
      </Show>

      <Show
        when={/\.html?$/i.test(path()) && !htmlRaw()}
        fallback={
          <Show
            when={/\.(csv|tsv|tab)$/i.test(path()) && !csvRaw()}
            fallback={
              <Show
                when={
                  /\.svg$/i.test(path()) &&
                  !svgRaw() &&
                  buffer().length <= 2 * 1024 * 1024
                }
                fallback={
                  <div class={["flex min-h-0 flex-1", diagram() && "flex-col", mermaidSplit() && "flex-col @min-[520px]/file:flex-row"]}>
                    <Show when={isMermaidPath(path()) && visual() && props.visible}>
                      <div class="min-w-0 flex-1">
                        <MermaidBuilder toolbarHost={toolbarHost} source={buffer()} dirty={dirty()}
                          save={() => void save()}
                          undo={() => view && undo(view)}
                          redo={() => view && redo(view)}
                          change={(previous,next) => {
                            if (!view || view.state.readOnly || view.state.doc.toString() !== previous) return;
                            view.dispatch({
                              changes: { from: 0, to: view.state.doc.length, insert: next },
                              annotations: isolateHistory.of("full"),
                            });
                          }}
                        />
                      </div>
                    </Show>
                    <Show when={diagram()}>
                      <DiagramEditor
                        source={buffer()}
                        dirty={dirty()}
                        raw={diagramRaw()}
                        toggle={() => setDiagramRaw(!diagramRaw())}
                        save={() => void save()}
                        undo={() => view && undo(view)}
                        redo={() => view && redo(view)}
                      />
                    </Show>
                    <div
                      class={
                        diagram() ? (diagramRaw() ? "min-h-0 flex-1" : "hidden") :
                        visual() && isMermaidPath(path()) ? "hidden" :
                        mermaidSplit()
                          ? "min-h-0 min-w-0 flex-1 border-b border-koma-border @min-[520px]/file:border-b-0 @min-[520px]/file:border-r"
                          : split() && isMarkdownPath(path())
                          ? "min-w-0 flex-1 border-r border-border/60"
                          : isMermaidPath(path()) && mermaidMode() === "rendered"
                            ? "hidden"
                            : "contents"
                      }
                    >
                      <CodeEditor
                        path={path()}
                        size={props.text.size}
                        content={buffer()}
                        preferences={preferences()}
                        overrideLanguage={props.tab.overrideLanguage}
                        extension={editorExtension()}
                        onChange={(content) => {
                          setBuffer(content);
                          props.document()?.change(content);
                        }}
                        onClose={props.onClose}
                        onSave={() => void save()}
                        onLanguageChange={setLangId}
                        onViewChange={viewChanged}
                      />
                    </div>
                    <Show when={split() && isMarkdownPath(path())}>
                      <div class="min-w-0 flex-1">
                        <LiveMarkdownPreview
                          path={path()}
                          workspace={props.workspace ?? null}
                          workspaceRoot={props.workspaceRoot ?? null}
                          visible={props.visible}
                          source={buffer()}
                          syncLine={syncLine()}
                          onSyncLineConsumed={() => setSyncLine(null)}
                          onOpenFile={(target) =>
                            void props.onOpenFile?.(target)
                          }
                        />
                      </div>
                    </Show>
                    <Show
                      when={
                        isMermaidPath(path()) && !visual() && mermaidMode() !== "raw"
                      }
                    >
                      <div class="min-h-0 min-w-0 flex-1">
                        <LazyMermaidPreview code={buffer()} />
                      </div>
                    </Show>
                  </div>
                }
              >
                <LazyImagePreview
                  src={`data:image/svg+xml;charset=utf-8,${encodeURIComponent(buffer())}`}
                  name={name()}
                  sizeLabel={formatBytes(props.text.size)}
                  reserveToggleSpace
                />
              </Show>
            }
          >
            <CsvPreview
              content={buffer()}
              delimiter={delimitedTextKind(path(), buffer()) ?? ","}
              onEdit={() => setCsvRaw(true)}
            />
          </Show>
        }
      >
        <HtmlPreview
          html={buffer()}
          path={path()}
          workspaceRoot={props.workspaceRoot ?? null}
          workspace={props.workspace ?? null}
        />
      </Show>
      <Show when={savingAs()}>
        <Dialog title="Save as" onDismiss={() => setSavingAs(false)}>
          <form onSubmit={saveCopy} class="flex flex-col gap-3">
            <label for="save-copy-name" class="text-xs text-muted-foreground">
              Filename relative to the workspace root
            </label>
            <Input
              id="save-copy-name"
              name="filename"
              value={name()}
              onInput={() => setCopyError("")}
            />
            <span role="status" class="text-xs text-destructive">
              {copyError()}
            </span>
            <div class="flex justify-end gap-2">
              <Button
                variant="ghost"
                type="button"
                onClick={() => setSavingAs(false)}
              >
                Cancel
              </Button>
              <Button type="submit">Save</Button>
            </div>
          </form>
        </Dialog>
      </Show>
    </div>
  );
}
