import {
  commands,
  type PageFile_Serialize,
  type PageScope,
  type ReviewPage_Serialize,
  type TurnView_Serialize,
  type UndoOutcome_Serialize,
  type WorkspaceEnv,
} from "@/core/commands";
import { errorMessage } from "@/core/errorMessage";
import {
  notifyRepositoryChanged,
  onRepositoryChanged,
  requestFileRefresh,
} from "@/core/gitChanges";
import type { MenuAction } from "@/ui/menu-items";
import { createEffect, createMemo, createSignal, createUniqueId, onCleanup, untrack } from "solid-js";
import { clock, commentTarget, commentText, files as countFiles, type Draft, problemText, type ReviewAgent, refusalText } from "./model";

type Notice = { text: string; error?: boolean; undo?: number };

type Kept = {
  scope: PageScope;
  notice?: Notice;
  chosen?: string;
  fileOpen: boolean;
  draft?: Draft;
  comment: string;
  /**
   * What was undone here, by the number that undoes it again. A finished turn
   * keeps showing its changes.
   */
  undone: ReadonlyMap<string, number | null>;
};

/** By repository: crossing phone width builds the pane again. */
export const kept = new Map<string, Kept>();

export type ReviewPaneProps = {
  repoRoot: string;
  workspace: WorkspaceEnv | null;
  visible: boolean;
  /** Changes when the repository may have. */
  revision?: unknown;
  agents: readonly ReviewAgent[];
  /** Puts text into an agent's input without Enter. Asks `may` right before. */
  insert(
    agent: ReviewAgent,
    text: string,
    may: () => boolean,
  ): Promise<boolean>;
};

/** The least time between two looks at the folder while agents write in it. */
const REFRESH_MS = 1_000;

export function createLocalReview(props: ReviewPaneProps) {
  const before = untrack(() => kept.get(props.repoRoot));
  const [scope, setScope] = createSignal<PageScope>(
    before?.scope ?? { kind: "latest" },
  );
  const [shown, setShown] = createSignal<ReviewPage_Serialize>();
  const [problem, setProblem] = createSignal<string>();
  const [loading, setLoading] = createSignal(true);
  const [behind, setBehind] = createSignal(false);
  const [busy, setBusy] = createSignal(false);
  const [notice, setNotice] = createSignal<Notice | undefined>(before?.notice);
  const [chosen, setChosen] = createSignal(before?.chosen);
  // Only a narrow card shows one of the two at a time.
  const [fileOpen, setFileOpen] = createSignal(before?.fileOpen ?? false);
  const [draft, setDraft] = createSignal<Draft | undefined>(before?.draft);
  const [comment, setComment] = createSignal(before?.comment ?? "");
  const [goBack, setGoBack] = createSignal<TurnView_Serialize>();
  const [stopping, setStopping] = createSignal(false);
  const [undone, setUndone] = createSignal<Kept["undone"]>(
    before?.undone ?? new Map(),
  );
  createEffect(
    (): Kept => ({
      scope: scope(),
      notice: notice(),
      chosen: chosen(),
      fileOpen: fileOpen(),
      draft: draft(),
      comment: comment(),
      undone: undone(),
    }),
    (now) =>
      void kept.set(
        untrack(() => props.repoRoot),
        now,
      ),
  );
  const listId = createUniqueId();
  let pane!: HTMLDivElement;
  let list: HTMLDivElement | undefined;
  let commentBox: HTMLTextAreaElement | undefined;

  const page = () => shown()?.page;
  const turns = () => shown()?.turns;
  const turn = createMemo(() => {
    const current = page()?.scope;
    return current?.kind === "turn"
      ? turns()?.turns.find((item) => item.id === current.id)
      : undefined;
  });
  const file = createMemo(() => {
    const all = page()?.files ?? [];
    return all.find((item) => item.path === chosen()) ?? all[0];
  });

  let alive = true;
  let request = 0;
  let started = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => {
    alive = false;
    clearTimeout(timer);
  });

  async function load() {
    clearTimeout(timer);
    timer = undefined;
    const id = ++request;
    setLoading(true);
    setBehind(false);
    try {
      const result = await commands.reviewPage(
        untrack(() => props.repoRoot),
        untrack(scope),
        untrack(() => props.workspace),
      );
      if (!alive || id !== request) return;
      setShown(result);
      setProblem(undefined);
      const { following, off } = result.turns;
      if (!following && !off && !started) {
        started = true;
        await follow(true);
      }
    } catch (cause) {
      if (alive && id === request) setProblem(problemText(cause));
    } finally {
      if (alive && id === request) setLoading(false);
    }
  }

  // Nothing moves under a person who is writing a comment.
  const mayMove = () =>
    !untrack(shown) || !untrack(draft) || !untrack(comment).trim();
  function refreshSoon() {
    timer ??= setTimeout(() => {
      timer = undefined;
      if (untrack(loading) || untrack(busy)) refreshSoon();
      else if (mayMove()) void load();
      else setBehind(true);
    }, REFRESH_MS);
  }
  onCleanup(
    onRepositoryChanged((root) => {
      if (root === untrack(() => props.repoRoot)) refreshSoon();
    }),
  );
  let seen = false;
  createEffect(
    () =>
      [
        props.visible,
        props.revision,
        // A turn begins or ends when an agent's state changes.
        props.agents.map((agent) => `${agent.pane}:${agent.status}`).join(),
      ] as const,
    ([visible]) => {
      if (!visible) {
        seen = false;
        return;
      }
      if (seen) refreshSoon();
      else if (mayMove()) void load();
      else setBehind(true);
      seen = true;
    },
  );
  function show(next: PageScope) {
    setScope(next);
    setChosen(undefined);
    setFileOpen(false);
    // The signal is read by `load` after this turn of the event loop.
    queueMicrotask(() => void load());
  }

  async function follow(on: boolean) {
    setStopping(false);
    setBusy(true);
    try {
      await commands.reviewFollow(props.repoRoot, on, props.workspace);
      if (!alive) return;
      setNotice({
        text: on
          ? "From now on Tyller keeps what each agent turn changes in this repository. You can turn it off in the menu above."
          : "Agent turns are no longer kept here. The kept ones were deleted.",
      });
      if (!on) setUndone(new Map());
    } catch (cause) {
      if (alive) setNotice({ text: errorMessage(cause), error: true });
    } finally {
      if (alive) setBusy(false);
    }
    if (alive) queueMicrotask(() => void load());
  }

  /** Every way files change here: one at a time, and each can be undone. */
  async function change(
    text: (paths: string[]) => string,
    run: () => Promise<UndoOutcome_Serialize>,
    after?: (outcome: UndoOutcome_Serialize) => void,
  ) {
    if (busy()) return;
    const { repoRoot, workspace } = props;
    setBusy(true);
    setNotice(undefined);
    try {
      const outcome = await run();
      if (outcome.done) {
        requestFileRefresh(repoRoot, workspace, outcome.paths);
        notifyRepositoryChanged(repoRoot, workspace);
      }
      if (!alive) return;
      if (outcome.done) {
        const notes = [text(outcome.paths)];
        if (outcome.skipped.length)
          notes.push(
            `Left alone: ${outcome.skipped.map((item) => item.path).join(", ")}.`,
          );
        if (outcome.stagedKept)
          notes.push("The staged version was left as it is.");
        if (outcome.paths.length && outcome.undo === null)
          notes.push("This cannot be undone.");
        setNotice({ text: notes.join(" "), undo: outcome.undo ?? undefined });
        after?.(outcome);
      } else if (outcome.refusal)
        setNotice({ text: refusalText(outcome.refusal), error: true });
    } catch (cause) {
      if (alive) setNotice({ text: errorMessage(cause), error: true });
    } finally {
      if (alive) setBusy(false);
    }
    if (alive) queueMicrotask(() => void load());
  }

  const pieceKey = (path: string, hunk?: string) =>
    `${page()?.from}:${page()?.to}:${path}:${hunk ?? ""}`;
  function undoPiece(target: PageFile_Serialize, hunk?: string) {
    const current = page();
    if (!current) return;
    const key = pieceKey(target.path, hunk);
    void change(
      () => `Undone in ${target.path}.`,
      () =>
        commands.reviewUndo(
          props.repoRoot,
          {
            from: current.from,
            to: current.to,
            path: target.path,
            oldPath: target.oldPath,
            hunk,
          },
          props.workspace,
        ),
      (outcome) => setUndone((all) => new Map(all).set(key, outcome.undo)),
    );
  }
  function takeBack(id: number) {
    void change(
      (paths) => `Brought back ${countFiles(paths.length)}.`,
      () =>
        commands.reviewRestore(
          props.repoRoot,
          { kind: "undo", id },
          null,
          props.workspace,
        ),
      () =>
        setUndone((all) => new Map([...all].filter(([, undo]) => undo !== id))),
    );
  }
  function restore(id: number, tree: string) {
    setGoBack(undefined);
    void change(
      (paths) =>
        `Went back to before the turn: ${countFiles(paths.length)} changed.`,
      () =>
        commands.reviewRestore(
          props.repoRoot,
          { kind: "beforeTurn", id },
          tree,
          props.workspace,
        ),
    );
  }
  async function markReviewed() {
    const current = page();
    if (!current || busy()) return;
    setBusy(true);
    try {
      await commands.reviewMarkReviewed(
        props.repoRoot,
        current.to,
        current.leftOut,
        props.workspace,
      );
      if (alive) setNotice(undefined);
    } catch (cause) {
      if (alive) setNotice({ text: errorMessage(cause), error: true });
    } finally {
      if (alive) setBusy(false);
    }
    if (alive) queueMicrotask(() => void load());
  }

  const target = createMemo(() => commentTarget(turn(), props.agents));
  const receiver = () => {
    const value = target();
    return "agent" in value ? value.agent : undefined;
  };
  const text = () => {
    const at = draft();
    return at ? commentText(at, comment()) : "";
  };
  async function sendComment() {
    const agent = receiver();
    if (!agent || !comment().trim() || busy()) return;
    const sent = text();
    setBusy(true);
    try {
      const done = await props.insert(agent, sent, () => {
        // It may have begun to ask while its tab came to the front.
        const now = untrack(target);
        return "agent" in now && now.agent.pane === agent.pane;
      });
      if (done && alive) {
        setDraft(undefined);
        setComment("");
        if (behind()) refreshSoon();
      }
    } finally {
      if (alive) setBusy(false);
    }
  }
  function cancelComment() {
    setDraft(undefined);
    setComment("");
    if (behind()) refreshSoon();
  }

  const menu = createMemo<MenuAction[]>(() => {
    const now = turns();
    const last = now?.lastUndo;
    const items: MenuAction[] = [];
    if (last)
      items.push(
        {
          label: `Take back the last undo (${countFiles(last.files)}, ${clock(last.at)})`,
          disabled: busy(),
          select: () => takeBack(last.id),
        },
        { label: "Turns", kind: "separator" },
      );
    items.push(
      now?.following
        ? {
            label: "Stop keeping agent turns…",
            disabled: busy(),
            select: () => setStopping(true),
          }
        : {
            label: "Keep agent turns",
            disabled: busy() || !now,
            select: () => void follow(true),
          },
    );
    return items;
  });

  const about = () => {
    const current = page();
    switch (current?.scope.kind) {
      case "new":
        return current.reviewedAt
          ? `Since ${clock(current.reviewedAt)}${current.reviewedOn ? ` on ${current.reviewedOn}` : ""}`
          : current.since
            ? `Since the first kept turn, ${clock(current.since)}`
            : "Since the last commit";
      case "uncommitted":
        return current.branch ? `On ${current.branch}` : "Not on a branch";
      case "branch":
        return `${current.branch ?? "This commit"} compared with ${current.base ?? "nothing"}`;
    }
  };
  const empty = () => {
    const current = page();
    switch (current?.scope.kind) {
      case "turn":
        return turn()?.running
          ? "Nothing changed in this turn yet."
          : "The files of this turn are as they were before it.";
      case "new":
        return "Nothing new to review.";
      case "uncommitted":
        return "Everything is committed.";
      default:
        return "This branch changed nothing.";
    }
  };
  const openFile = (path: string) => {
    setChosen(path);
    setFileOpen(true);
    queueMicrotask(() => {
      const back = pane.querySelector<HTMLElement>("[data-review-back]");
      if (back?.getClientRects().length) back.focus({ preventScroll: true });
    });
  };
  const rowId = (index: number) => `${listId}-${index}`;
  const fileIndex = () =>
    page()?.files.findIndex((item) => item.path === file()?.path) ?? -1;
  return {
    get pane() { return pane; },
    set pane(value: typeof pane) { pane = value; },
    page,
    turns,
    show,
    loading,
    load,
    menu,
    turn,
    about,
    busy,
    setGoBack,
    markReviewed,
    notice,
    takeBack,
    setNotice,
    follow,
    behind,
    problem,
    empty,
    file,
    fileOpen,
    rowId,
    fileIndex,
    get list() { return list; },
    set list(value: typeof list) { list = value; },
    openFile,
    setChosen,
    chosen,
    undone,
    pieceKey,
    undoPiece,
    draft,
    setDraft,
    get commentBox() { return commentBox; },
    set commentBox(value: typeof commentBox) { commentBox = value; },
    setFileOpen,
    comment,
    setComment,
    sendComment,
    cancelComment,
    receiver,
    target,
    text,
    goBack,
    restore,
    stopping,
    setStopping,
  };
}
