import { commands, type Settings_Serialize } from "@/core/commands";
import { parentDir } from "@/core/pathParent";
import { IS_WINDOWS } from "@/core/platform";
import { useTopic } from "@/core/state";
import { isMarkdownPath, isMermaidPath } from "@/core/utils";
import { listenPreview } from "@/features/control/preview";
import { selectionReader } from "@/features/control/workspaceTools";
import { SYNTAX_MAX_BYTES } from "@/features/editor/CodeEditor";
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
import { markdownMindMap, rememberMarkdownView } from "@/features/markdown/lib/markmapView";
import {
  type MermaidMode,
  mermaidView,
  pendingSplitLine,
  pendingSplitTabs,
  rememberMermaidView,
  splitTabs,
} from "@/features/preview/splitIntent";
import { toast } from "@/ui/toast";
import { startCompletion } from "@codemirror/autocomplete";
import { redo, undo } from "@codemirror/commands";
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
import { EditorView } from "@codemirror/view";
import { createEffect, createMemo, createSignal, onCleanup, onSettled, untrack } from "solid-js";
import type {
  FilePaneProps,
  PendingJump,
  TextPaneRuntime,
} from "./filePaneTypes";

export type TextFileProps = FilePaneProps & {
  text: Extract<DocumentState, { kind: "text" }>;
  dirty: boolean;
  conflict: DocumentConflict | null;
  document(): ReturnType<typeof createFileDocument> | undefined;
  takePendingJump(): PendingJump | undefined;
  deferJump(line: number, column?: number, focus?: boolean): void;
  bindTextRuntime(runtime: TextPaneRuntime): () => void;
  reportError(error: unknown): void;
};

export function createTextFilePane(props: TextFileProps) {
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
  const [mindMap, setMindMap] = createSignal(false);
  function selectMindMap(enabled: boolean) {
    setMindMap(enabled);
    rememberMarkdownView(props.tab.id, path(), enabled);
  }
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
    else if (isMarkdownPath(path())) {
      selectMindMap(false);
      setSplit(split);
    }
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
    setMindMap(isMarkdownPath(currentPath) && !untrack(split) &&
      markdownMindMap(props.tab.id, currentPath, untrack(buffer)));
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
          if (mindMap()) selectMindMap(false);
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
  return {
    path,
    split,
    reportError,
    syncFromEditor,
    setSplit,
    mindMap,
    selectMindMap,
    mermaidMode,
    selectMermaidMode,
    get toolbarHost() { return toolbarHost; },
    set toolbarHost(value: typeof toolbarHost) { toolbarHost = value; },
    htmlRaw,
    setHtmlRaw,
    svgRaw,
    setSvgRaw,
    conflict,
    dirty,
    save,
    csvRaw,
    buffer,
    diagram,
    mermaidSplit,
    visual,
    get view() { return view; },
    set view(value: typeof view) { view = value; },
    diagramRaw,
    setDiagramRaw,
    preferences,
    editorExtension,
    setBuffer,
    setLangId,
    viewChanged,
    syncLine,
    setSyncLine,
    name,
    setCsvRaw,
    savingAs,
    setSavingAs,
    saveCopy,
    setCopyError,
    copyError,
  };
}
