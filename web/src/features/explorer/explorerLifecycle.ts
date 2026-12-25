import { parentDir } from "@/core/pathParent";
import { excludeNestedSources } from "@/features/explorer/lib/batchMove";
import { places, rememberPlace } from "@/features/explorer/lib/places";
import { createEffect, createMemo, createSignal, onCleanup, untrack } from "solid-js";
import { createExplorerDrag } from "./drag";
import type { ExplorerProps } from "./ExplorerTree";
import type { createExplorerState } from "./explorerState";
import type { createExplorerOperations } from "./explorerOperations";
import { SLOW_MS } from "./explorerScope";

export function createExplorerLifecycle(props: ExplorerProps, state: ReturnType<typeof createExplorerState>, operations: ReturnType<typeof createExplorerOperations>) {
  const { enabled, query, edit, isDirectory, windows, root, selected, select, names, reportError, expanded, expand, setContextOpen, setEdit, shownMeta, node, token, explorer, liveId, tree, setSelected, anchor, setAnchor, keyPath, placeKey, search, focusTree, selectWhenListed, setSelectWhenListed, scrollTo, reveal, setReveal, held, closeSearch, setSearch, spaceId } = state;
  const { copy, move } = operations;

  const drag = createExplorerDrag({
    enabled: () => enabled() && !query().trim() && !edit(),
    viewport: () => state.viewport,
    target: ({ path }) =>
      path
        ? isDirectory(path)
          ? path
          : parentDir(path, windows, root())
        : root(),
    parent: (path) => parentDir(path, windows, root()),
    selected(path) {
      if (selected().has(path))
        return excludeNestedSources([...selected()], windows);
      select(path);
      return [path];
    },
    label: names,
    onInternalDrop(sources, { hit, destination }, copyDrop) {
      if (copyDrop) copy(sources, destination, true);
      else move(sources, hit.path);
    },
    onExternalDrop: (sources, destination) => copy(sources, destination, false),
    pathDropTarget: () => props.pathDropTarget,
    onError: reportError,
  });

  createEffect(
    () => {
      const path = drag.destination();
      return enabled() && path && path !== root() && !expanded().has(path)
        ? path
        : null;
    },
    (path) => {
      if (!path) return;
      const timer = setTimeout(() => expand(path, true), 700);
      return () => clearTimeout(timer);
    },
  );

  createEffect(
    () => enabled(),
    (active) => {
      if (active) return;
      state.cancelConflict?.();
      state.revealExpansion = undefined;
      setContextOpen(false);
      setEdit(null);
    },
  );

  const loaded = () => !!shownMeta() && !!node(root())?.children;
  createEffect(
    () => {
      const session = token();
      const meta = explorer.meta();
      const nodes = explorer.nodes();
      return session && liveId() && meta && nodes[meta.root]?.children
        ? { session, meta, nodes }
        : undefined;
    },
    (tree) => {
      if (tree) state.lastTree = tree;
    },
  );
  const [slow, setSlow] = createSignal(false);
  createEffect(
    () => props.visible !== false && !loaded(),
    (waiting) => {
      if (!waiting) return;
      const timer = setTimeout(() => setSlow(true), SLOW_MS);
      return () => {
        clearTimeout(timer);
        setSlow(false);
      };
    },
  );
  createEffect(
    () => [tree().rowIndices, loaded(), props.activeFilePath] as const,
    ([indices, ready, active]) => {
      if (!ready) return;
      const currentSelection = untrack(selected);
      const remaining = new Set(
        [...currentSelection].filter((path) => indices.has(path)),
      );
      if (remaining.size !== currentSelection.size) setSelected(remaining);
      const selectedPath = untrack(anchor);
      if (selectedPath && !remaining.has(selectedPath)) setAnchor(null);
      const activePath = active ? keyPath(active) : null;
      if (
        activePath !== state.lastActivePath &&
        // The Space's tabs can arrive after its folder.
        (activePath ? indices.has(activePath) : state.announced)
      ) {
        state.lastActivePath = activePath;
        if (activePath) select(activePath, true);
      }
    },
  );
  function announce() {
    if (state.announced || !untrack(liveId)) return;
    state.announced = true;
    if (!untrack(() => props.activeFilePath)) state.lastActivePath = null;
    props.onReady();
  }
  createEffect(() => [loaded(), liveId()] as const, ([ready]) => {
    if (!ready) return;
    if (state.settled) {
      announce();
      return;
    }
    let settle = 0;
    // The list measures itself first; a few frames at most.
    const attempt = (left: number) => {
      settle = requestAnimationFrame(() => {
        if (
          left &&
          state.viewport?.clientHeight &&
          tree().rows.length &&
          !state.viewport.querySelector("[data-virtual-row-index]")
        ) {
          attempt(left - 1);
          return;
        }
        state.settled = true;
        if (state.place) {
          state.topRow = state.place.row;
          state.list?.scrollToIndex(Math.min(state.topRow, tree().rows.length - 1), {
            align: "start",
          });
        }
        state.place = undefined;
        announce();
      });
    };
    attempt(10);
    return () => cancelAnimationFrame(settle);
  });
  createEffect(
    () => explorer.openingError() || node(root())?.error,
    (error) => {
      if (!error) return;
      // Refused or gone: its old files must not show again.
      state.lastTree = undefined;
      const kept = places.get(placeKey);
      if (kept) kept.tree = undefined;
      props.onFail();
    },
  );
  createEffect(
    () => props.front,
    (front) => {
      if (!front || !props.takeFocus()) return;
      cancelAnimationFrame(state.focusFrame);
      state.focusFrame = requestAnimationFrame(() => {
        const input = search()
          ? state.container.querySelector<HTMLInputElement>(
              'input[aria-label="Search files"]',
            )
          : null;
        if (input) input.focus({ preventScroll: true });
        else focusTree();
      });
    },
  );
  createEffect(
    () => {
      const paths = selectWhenListed();
      return paths.length
        ? paths.filter((path) => tree().rowIndices.has(path))
        : paths;
    },
    (visible) => {
      if (!visible.length) return;
      setSelectWhenListed([]);
      setSelected(new Set(visible));
      setAnchor(visible.at(-1) ?? null);
      scrollTo(visible[0]);
    },
  );

  const revealStep = createMemo(() => {
    const path = reveal();
    const meta = explorer.meta();
    const rootId = liveId();
    if (!path || !meta || !rootId || props.visible === false) return;
    if (tree().rowIndices.has(path)) return { path, select: true } as const;
    const parents: string[] = [];
    let parent = parentDir(path, windows);
    while (parent !== meta.root && parent !== path) {
      parents.unshift(parent);
      const next = parentDir(parent, windows);
      if (next === parent) return;
      parent = next;
    }
    if (parent !== meta.root) return;
    for (const directory of parents) {
      const entry = node(directory);
      if (entry?.entry?.kind !== "dir") return;
      if (!expanded().has(directory))
        return { path: directory, select: false, rootId } as const;
    }
  });
  createEffect(revealStep, (step) => {
    if (!step) return;
    if (step.select) {
      setReveal(null);
      state.revealExpansion = undefined;
      select(step.path, true);
    } else if (step.path !== state.revealExpansion) {
      state.revealExpansion = step.path;
      expand(step.path, true, step.rootId);
    }
  });
  createEffect(
    () => [tree(), edit()] as const,
    ([model, editing]) => {
      if (
        editing &&
        editing.kind !== "rename" &&
        model.rows.some(
          (row) => row.kind === "create" && row.path === editing.path,
        )
      )
        scrollTo(editing.path, true);
    },
  );

  createEffect(
    // Without a handle the app keeps a wish for focus until there is one.
    () => props.front && props.visible !== false && !held(),
    (visible) => {
      if (!visible) return;
      props.register?.({
        focus() {
          focusTree();
          const first = tree().entries[0];
          if (!selected().size && first) select(first.path, true);
        },
        isFocused: () => state.container.contains(document.activeElement),
        focusSearch() {
          if (
            search() &&
            document.activeElement?.getAttribute("aria-label") ===
              "Search files"
          )
            closeSearch();
          else {
            setSearch(true);
            state.container
              .querySelector<HTMLInputElement>(
                'input[aria-label="Search files"]',
              )
              ?.focus();
          }
        },
        reveal(path) {
          closeSearch();
          state.revealExpansion = undefined;
          setReveal(keyPath(path));
        },
      });
      return () => props.register?.(undefined);
    },
  );
  onCleanup(() => {
    if (state.settled)
      rememberPlace(spaceId, placeKey, {
        row: state.topRow,
        active: state.lastActivePath,
        selected: untrack(selected),
        anchor: untrack(anchor),
        tree: state.lastTree,
      });
    cancelAnimationFrame(state.frame);
    cancelAnimationFrame(state.focusFrame);
    state.cancelConflict?.();
  });
  return {
    slow,
    drag,
  };
}
