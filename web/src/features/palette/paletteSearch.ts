import {
  commands,
  type PaletteBase,
  type PalettePage,
  type PaletteRows_Serialize,
  type PaletteTheme,
  type WorkspaceEnv,
} from "@/core/commands";
import type { Icon } from "@/ui/Icon";
import type { ComponentProps, JSX } from "@solidjs/web";
import { createEffect, createMemo, createSignal, createUniqueId, untrack } from "solid-js";
import { closeThen as dismissThen } from "./lib/closeThen";
import { cancelPaletteQuery, queryPalette } from "./query";

export type PaletteAction = {
  id: string;
  title: string;
  group: string;
  keywords?: readonly string[];
  disabledReason?: string;
  trailing?: string;
  shortcutLabel?: string | null;
  icon?: ComponentProps<typeof Icon>["icon"];
  run(): void;
};

export type Props = {
  initialMode: "commands" | "files" | "content";
  actions: readonly PaletteAction[];
  root: string | null;
  env: WorkspaceEnv;
  showHidden: boolean;
  themes?: readonly PaletteTheme[];
  themeId?: string;
  onPreviewTheme?: (id: string | null) => void;
  onCommitTheme?: (id: string) => void;
  insertCommand?: ((command: string) => void) | null;
  onOpenFile: (
    path: string,
    line?: number,
    column?: number,
    side?: boolean,
  ) => void;
  onOpenContentHit?: (path: string, line: number) => void;
  onDismiss: () => void;
};

export type Row = {
  id: string;
  content(): JSX.Element;
  select?: (side: boolean) => void;
  theme?: string;
  file?: boolean;
};

export type Group = {
  key?: string;
  heading?: string;
  rows: readonly Row[];
  status?: string;
};

type SearchMode = PaletteRows_Serialize["mode"];

type CachedResult = {
  scope: string;
  request: object;
  result: PaletteRows_Serialize;
};

function searchMode(query: string, base: PaletteBase, page: PalettePage) {
  if (page === "themes") return "themes";
  if (query.startsWith("#")) return "content";
  if (query.startsWith(">")) return "history";
  if (query.startsWith("?")) return "help";
  if (base === "files" || query.startsWith("/")) return "files";
  return "commands";
}

export function createPaletteSearch(props: Props) {
  const listId = createUniqueId();
  const initialQuery = (mode: Props["initialMode"]) =>
    mode === "content" ? "#" : "";
  const [query, setQuery] = createSignal(
    initialQuery(untrack(() => props.initialMode)),
  );
  const [page, setPage] = createSignal<PalettePage>("root");
  const [results, setResults] = createSignal<
    Partial<Record<SearchMode, CachedResult>>
  >({});
  const [failedRequest, setFailedRequest] = createSignal<object>();
  let input: HTMLInputElement | undefined;
  let previousMode = untrack(() => props.initialMode);
  createEffect(
    () => props.initialMode,
    (next) => {
      if (next === previousMode) return;
      previousMode = next;
      setQuery(initialQuery(next));
      setPage("root");
      setSelected(undefined);
      input?.focus();
    },
  );
  const [selected, setSelected] = createSignal<string>();
  const [retry, setRetry] = createSignal(0);
  const base = (): PaletteBase =>
    props.initialMode === "files" ? "files" : "commands";
  const mode = createMemo(() => searchMode(query(), base(), page()));
  const actions = createMemo(
    () => new Map(props.actions.map((action) => [action.id, action])),
  );

  const closeThen = (fn: () => void) => dismissThen(props.onDismiss, fn);

  function changePage(next: PalettePage) {
    setPage(next);
    setQuery("");
    setSelected(undefined);
    input?.focus();
  }

  function runAction(action: PaletteAction) {
    if (action.id === "theme.pick") return changePage("themes");
    if (action.id === "search.content") return setQuery("#");
    if (action.id === "history.open") return setQuery(">");
    void commands.paletteRecordUse(action.id).catch(() => {});
    closeThen(action.run);
  }

  function openFile(
    path: string,
    line?: number,
    column?: number,
    side?: boolean,
    content = false,
  ) {
    const open = props.onOpenFile;
    const openContent = props.onOpenContentHit;
    closeThen(() => {
      if (content && line !== undefined && openContent) openContent(path, line);
      else open(path, line, column, side);
    });
  }

  createEffect(
    () =>
      mode() === "files" && props.root
        ? { root: props.root, env: props.env, hidden: props.showHidden }
        : undefined,
    (scope) => {
      if (!scope) return;
      const warm = (cancel: boolean) => {
        void commands
          .fsWarmIndex(
            scope.root,
            scope.env,
            scope.hidden,
            "palette-files-warm",
            cancel,
          )
          .catch(() => {});
      };
      warm(false);
      return () => warm(true);
    },
  );

  const scopeKey = () => {
    const env = props.env;
    return JSON.stringify([
      props.root,
      env.kind,
      env.kind === "wsl" ? env.distro : "",
      props.showHidden,
    ]);
  };
  const request = createMemo(() => {
    retry();
    const currentMode = mode();
    if (
      (currentMode === "history" && !props.insertCommand) ||
      (currentMode === "files" && !props.root) ||
      (currentMode === "content" &&
        (!props.root || query().slice(1).trim().length < 2))
    )
      return;
    return {
      scopeKey: scopeKey(),
      native: {
        query: query(),
        base: base(),
        page: page(),
        commands: currentMode === "commands" ? props.actions : undefined,
        themes: currentMode === "themes" ? props.themes : undefined,
      },
      scope: {
        root: props.root,
        workspace: props.env,
        showHidden: props.showHidden,
      },
      delay:
        currentMode === "content" ? 140 : currentMode === "history" ? 80 : 0,
    };
  });

  const failed = () => {
    const current = request();
    return current !== undefined && failedRequest() === current;
  };

  let inFlight: object | undefined;
  createEffect(request, (requested) => {
    setSelected(undefined);
    if (inFlight && (!requested || requested.delay)) {
      inFlight = undefined;
      void cancelPaletteQuery().catch(() => {});
    }
    if (!requested) return;
    const { native, scope, delay } = requested;
    let active = true;
    const search = async () => {
      inFlight = requested;
      try {
        const result = await queryPalette(native, scope);
        if (active && result)
          setResults((previous) => ({
            ...previous,
            [result.mode]: {
              scope: requested.scopeKey,
              request: requested,
              result,
            },
          }));
      } catch {
        if (active) setFailedRequest(requested);
      } finally {
        if (inFlight === requested) inFlight = undefined;
      }
    };
    let timer: ReturnType<typeof setTimeout> | undefined;
    if (delay) {
      timer = setTimeout(search, delay);
    } else {
      void search();
    }
    return () => {
      active = false;
      clearTimeout(timer);
    };
  });
  return {
    mode,
    results,
    scopeKey,
    setRetry,
    failed,
    actions,
    runAction,
    changePage,
    base,
    query,
    openFile,
    closeThen,
    setQuery,
    get input() { return input; },
    set input(value: typeof input) { input = value; },
    selected,
    listId,
    page,
    get inFlight() { return inFlight; },
    set inFlight(value: typeof inFlight) { inFlight = value; },
    request,
    setSelected,
  };
}
