import { FileIcon } from "@/ui/file-icon";
import { ArrowTurnBackwardIcon, TerminalIcon, Tick02Icon } from "@hugeicons/core-free-icons";
import { createEffect, createMemo, onCleanup, Show } from "solid-js";
import { FilePath } from "./FilePath";
import { cancelPaletteQuery } from "./query";
import type { Props, createPaletteSearch, Group, Row } from "./paletteSearch";
import { PaletteIcon, Shortcut, KeyHint } from "./PaletteDecorations";

const COMMAND_GROUPS = [
  "General",
  "Spaces",
  "Tabs",
  "Panes",
  "Git",
  "Search",
  "View",
  "AI",
];

export function createPaletteRows(props: Props, paletteSearch: ReturnType<typeof createPaletteSearch>) {
  const { mode, results, scopeKey, setRetry, failed, actions, runAction, changePage, base, query, openFile, closeThen, setQuery, selected, listId, page, request, setSelected } = paletteSearch;

  const groups = createMemo<readonly Group[]>(() => {
    const currentMode = mode();
    const cached = results()[currentMode];
    const rows = cached?.scope === scopeKey() ? cached.result : undefined;
    const error: Group = {
      key: "error",
      status: "Search failed",
      rows: [
        {
          id: "retry",
          content: () => "Retry",
          select: () => setRetry((value) => value + 1),
        },
      ],
    };
    switch (currentMode) {
      case "commands": {
        if (failed()) return [error];
        if (rows?.mode !== "commands") return [];
        const grouped = new Map<string, Row[]>();
        const candidates = rows.rows.flatMap((id) => {
          const action = actions().get(id);
          return action ? [action] : [];
        });
        for (const action of candidates) {
          const right =
            action.disabledReason ?? action.trailing ?? action.shortcutLabel;
          const row: Row = {
            id: action.id,
            select: action.disabledReason ? undefined : () => runAction(action),
            content: () => (
              <>
                <Show when={action.icon}>
                  {(icon) => <PaletteIcon icon={icon()} />}
                </Show>
                <span class="truncate">{action.title}</span>
                <Show when={right}>
                  <Shortcut
                    class={action.disabledReason ? "tracking-normal" : ""}
                  >
                    {right}
                  </Shortcut>
                </Show>
              </>
            ),
          };
          const group = grouped.get(action.group);
          if (group) group.push(row);
          else grouped.set(action.group, [row]);
        }
        return [...new Set([...COMMAND_GROUPS, ...grouped.keys()])].flatMap(
          (heading) => {
            const group = grouped.get(heading);
            return group ? [{ heading, rows: group }] : [];
          },
        );
      }
      case "themes": {
        const themes = new Map(props.themes?.map((theme) => [theme.id, theme]));
        const back: Row = {
          id: "theme:back",
          content: () => (
            <>
              <PaletteIcon icon={ArrowTurnBackwardIcon} />
              <span>Back</span>
            </>
          ),
          select: () => changePage("root"),
        };
        if (failed()) return [{ heading: "Themes", rows: [back] }, error];
        const items: Row[] = [back];
        if (rows?.mode === "themes") {
          for (const id of rows.rows) {
            const theme = themes.get(id);
            if (!theme) continue;
            items.push({
              id: `theme:${id}`,
              theme: id,
              content: () => (
                <>
                  <span class="truncate">{theme.name}</span>
                  <Show when={props.themeId === id}>
                    <PaletteIcon
                      icon={Tick02Icon}
                      class="ml-auto text-muted-foreground"
                    />
                  </Show>
                </>
              ),
              select: () => {
                props.onCommitTheme?.(id);
                props.onDismiss();
              },
            });
          }
        }
        return [
          {
            heading: "Themes",
            rows: items,
            status: rows && items.length === 1 ? "No themes" : undefined,
          },
        ];
      }
      case "files": {
        const heading = "Files";
        if (!props.root)
          return [
            { heading, rows: [], status: "Open a folder to search its files" },
          ];
        if (failed()) return [{ ...error, heading }];
        if (rows?.mode !== "files") {
          return [
            {
              heading,
              rows: [],
              status: (base() === "commands"
                ? query().slice(1)
                : query()
              ).trim()
                ? "Searching..."
                : undefined,
            },
          ];
        }
        const line = rows.target.line ?? undefined;
        const items = rows.rows.map(
          (hit): Row => ({
            id: `file:${hit.path}`,
            file: true,
            content: () => (
              <>
                <FileIcon name={hit.name} class="size-4 shrink-0" />
                <FilePath path={hit.rel || hit.name} indices={hit.indices} />
                <Show when={line !== undefined}>
                  <Shortcut class="font-mono tracking-normal">:{line}</Shortcut>
                </Show>
              </>
            ),
            select: (side) =>
              openFile(hit.path, line, rows.target.column ?? undefined, side),
          }),
        );
        return [
          {
            key: "files",
            heading:
              !rows.target.query && items.length ? "Recent files" : heading,
            rows: items,
            status: items.length
              ? undefined
              : rows.target.query
                ? "No matching files"
                : "Type a file name",
          },
        ];
      }
      case "content": {
        const heading = "Contents";
        if (!props.root)
          return [{ heading, rows: [], status: "No workspace root" }];
        if (query().slice(1).trim().length < 2)
          return [{ heading, rows: [], status: "Type at least 2 characters" }];
        if (failed()) return [{ ...error, heading }];
        const items =
          rows?.mode === "content"
            ? rows.rows.map(
                (hit): Row => ({
                  id: `content:${hit.path}:${hit.line}`,
                  content: () => (
                    <>
                      <FileIcon
                        name={hit.rel.split(/[\\/]/).at(-1) || hit.rel}
                        class="size-4 shrink-0"
                      />
                      <span class="min-w-0 flex-1 truncate font-mono text-[11.5px]">
                        {hit.text.trim()}
                      </span>
                      <span class="ml-auto max-w-64 shrink-0 truncate text-[11px] font-normal text-muted-foreground">
                        {hit.rel}:{hit.line}
                      </span>
                    </>
                  ),
                  select: () =>
                    openFile(hit.path, hit.line, undefined, undefined, true),
                }),
              )
            : [];
        return [
          {
            heading,
            rows: items,
            status: items.length
              ? undefined
              : rows
                ? "No matches"
                : "Searching...",
          },
        ];
      }
      case "history": {
        const heading = "Command history";
        const insert = props.insertCommand;
        if (!insert)
          return [
            { heading, rows: [], status: "Open a terminal to run history" },
          ];
        if (failed()) return [{ ...error, heading }];
        const items =
          rows?.mode === "history"
            ? rows.rows.map(
                (command): Row => ({
                  id: `history:${command}`,
                  content: () => (
                    <>
                      <PaletteIcon icon={TerminalIcon} />
                      <span class="min-w-0 flex-1 truncate font-mono text-[11.5px]">
                        {command}
                      </span>
                    </>
                  ),
                  select: () => closeThen(() => insert(command)),
                }),
              )
            : [];
        return [
          {
            heading,
            rows: items,
            status: items.length
              ? undefined
              : rows
                ? "No history"
                : "Searching...",
          },
        ];
      }
      case "help":
        if (failed()) return [{ ...error, heading: "Search modes" }];
        return [
          {
            heading: "Search modes",
            rows:
              rows?.mode === "help"
                ? rows.hints.map(
                    (hint): Row => ({
                      id: `hint:${hint.sigil}`,
                      content: () => (
                        <>
                          <KeyHint>{hint.sigil}</KeyHint>
                          <span>{hint.label}</span>
                        </>
                      ),
                      select: () => {
                        setQuery(hint.sigil);
                        paletteSearch.input?.focus();
                      },
                    }),
                  )
                : [],
          },
        ];
    }
  });

  const selectable = createMemo(() =>
    groups().flatMap(({ rows }) => rows.filter((row) => row.select)),
  );
  const active = createMemo(
    () => selectable().find((row) => row.id === selected()) ?? selectable()[0],
  );
  const selectedId = () => {
    const row = active();
    return row && optionId(row);
  };
  const optionId = (row: Row) => `${listId}-${encodeURIComponent(row.id)}`;

  createEffect(
    () => ({ inThemes: page() === "themes", theme: active()?.theme }),
    ({ inThemes, theme }) => {
      if (!inThemes) return;
      const preview = props.onPreviewTheme;
      if (!preview) return;
      if (theme === undefined) {
        preview(null);
        return;
      }
      const timer = setTimeout(() => preview(theme), 140);
      return () => clearTimeout(timer);
    },
  );
  createEffect(
    () => page() === "themes",
    (inThemes) => {
      if (inThemes) return () => props.onPreviewTheme?.(null);
    },
  );

  onCleanup(() => {
    if (paletteSearch.inFlight) void cancelPaletteQuery().catch(() => {});
  });
  function keyDown(event: KeyboardEvent) {
    if (event.isComposing || event.keyCode === 229) return;
    if (event.key === "Backspace" && page() === "themes" && !query()) {
      event.preventDefault();
      event.stopPropagation();
      changePage("root");
      return;
    }
    if (event.key === "Enter") {
      event.preventDefault();
      event.stopPropagation();
      if (failed() || results()[mode()]?.request === request()) {
        active()?.select?.(event.metaKey || event.ctrlKey);
      }
      return;
    }
    const previous =
      event.key === "ArrowUp" ||
      (event.ctrlKey && (event.key === "p" || event.key === "k"));
    const following =
      event.key === "ArrowDown" ||
      (event.ctrlKey && (event.key === "n" || event.key === "j"));
    const first = event.key === "Home" || (event.metaKey && previous);
    const last = event.key === "End" || (event.metaKey && following);
    const current = active();
    if (!(first || last || previous || following) || !current) return;
    event.preventDefault();
    event.stopPropagation();
    const rows = selectable();
    const direction = previous ? -1 : 1;
    let next = first
      ? rows[0]
      : last
        ? rows[rows.length - 1]
        : rows[(rows.indexOf(current) + direction + rows.length) % rows.length];
    if (event.altKey && !first && !last) {
      const grouped = groups();
      const groupIndex = grouped.findIndex(({ rows }) =>
        rows.includes(current),
      );
      const adjacent = previous
        ? grouped.slice(0, groupIndex).reverse()
        : grouped.slice(groupIndex + 1);
      next =
        adjacent.flatMap(
          ({ rows }) => rows.find((row) => row.select) ?? [],
        )[0] ?? next;
    }
    setSelected(next.id);
    document
      .getElementById(optionId(next))
      ?.scrollIntoView?.({ block: "nearest" });
  }
  return {
    keyDown,
    selectedId,
    groups,
    optionId,
    active,
  };
}
