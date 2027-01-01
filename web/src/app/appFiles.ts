import type { AppShortcuts } from "@/app/appShortcuts";
import { reportError } from "@/app/close";
import { commands, type WorkspaceEnv } from "@/core/commands";
import { toast } from "@/ui/toast";
import { workspacePathOpen } from "@/web/remoteApi";
import { onCleanup } from "solid-js";

/** Opening files, Git history and reviews, and closing deleted files. */
export function createAppFiles(app: AppShortcuts) {
  const {
    repository,
    explorerRoot,
    meta,
    environment,
    open,
    uncover,
    space,
    cards,
    joinCard,
    nextCard,
    splitTab,
    previews,
    paneRuntime,
    sidebar,
    remote,
    remoteTabs,
    setDeletedCloseIds,
    setDeletedCloseResolver,
    close,
    later,
  } = app;
  later.openFileToSide = openFileToSide;
  async function openGitHistory(path = repository.graphPath() ?? explorerRoot()) {
    const spaceId = meta()?.id,
      env = environment();
    if (!spaceId || !path) return;
    const info = await commands.gitResolveRepo(path, env ?? null);
    if (spaceId !== meta()?.id || env !== environment()) return;
    if (!info) throw new Error("No Git repository at this path.");
    open({ kind: "gitHistory", repoRoot: info.repoRoot, branch: info.branch });
  }
  let reviewRequest = 0;
  /** The review beside the terminal; where there is no room, in front. */
  async function openReview(
    pull?: WindowEventMap["tyller:open-github-item"]["detail"],
  ) {
    const spaceId = meta()?.id;
    const path = pull?.folder ?? repository.graphPath() ?? explorerRoot();
    if (!spaceId || !path || !later.localSpace()) return;
    const request = ++reviewRequest;
    const info = await commands.gitResolveRepo(path, null);
    if (request !== reviewRequest || spaceId !== meta()?.id || !later.localSpace())
      return;
    if (!info) throw new Error("No Git repository at this path.");
    uncover();
    const { selectReviewPull } = await import("@/features/review/pullSelection");
    if (request !== reviewRequest || spaceId !== meta()?.id) return;
    const select = () =>
      selectReviewPull(pull && { ...pull, folder: info.repoRoot });
    const known = space()?.tabs.find(
      (tab) => tab.kind === "review" && tab.repoRoot === info.repoRoot,
    );
    if (known) {
      select();
      later.focusTab(known.id);
      return;
    }
    const current = space()?.activeTabId;
    const id = await commands.workspaceCommand({
      kind: "openTab",
      spaceId,
      tab: { kind: "review", repoRoot: info.repoRoot },
      activate: false,
    });
    if (id == null || request !== reviewRequest || spaceId !== meta()?.id) return;
    select();
    if (window.innerWidth >= 900 && current != null) {
      if (cards.many()) await joinCard(id, nextCard());
      else await splitTab(id, "right", current);
    }
    later.focusTab(id);
  }
  const onPullReview = (event: WindowEventMap["tyller:open-github-item"]) => {
    void openReview(event.detail).catch(reportError);
  };
  window.addEventListener("tyller:open-github-item", onPullReview);
  onCleanup(() => {
    reviewRequest++;
    window.removeEventListener("tyller:open-github-item", onPullReview);
  });
  function openFile(path: string, pin = false) {
    uncover();
    void previews.openFile(path, pin).catch(reportError);
  }
  const isMarkdownPath = (p: string) => /\.(md|markdown|mdx)$/i.test(p);
  async function openFileToSide(path: string, line?: number) {
    uncover();
    const existed = (space()?.tabs ?? []).some(
      (t) => t.kind === "editor" && t.path === path,
    );
    const id = await previews.openFile(path, true, undefined, {
      activate: false,
    });
    if (id == null) return;
    const current = space()?.activeTabId ?? 0;
    if (cards.many()) await joinCard(id, nextCard());
    else if (id !== current) await splitTab(id, "right", current);
    else await splitTab(id, "right");
    if (!existed && isMarkdownPath(path)) {
      void commands
        .workspaceCommand({ kind: "setMarkdownView", tabId: id, rendered: true })
        .catch(reportError);
    }
    if (line !== undefined) {
      if (id === current) paneRuntime.focusTab(id);
      paneRuntime.navigateEditor(id, line, false);
    }
  }
  function openTerminal(path: string) {
    open({ kind: "terminal", cwd: path, blocks: false, private: false });
  }
  async function pinRepository(path: string | null) {
    if (await repository.setTarget(path)) sidebar.openView("source-control");
  }
  async function canReplace(path: string, env: WorkspaceEnv | null) {
    if (remote) {
      try {
        const answer = await workspacePathOpen(env, path);
        if (answer.anotherSpace)
          toast.warning("This file is open in another Space");
        return !answer.open;
      } catch (error) {
        reportError(error);
        return false;
      }
    }
    const plans = await Promise.all(
      [false, true].map((dirty) =>
        commands.workspaceClosePlan({
          kind: "deletedPaths",
          env: env ?? { kind: "local" },
          paths: [path],
          dirty,
        }),
      ),
    );
    return plans.every((plan) => plan.closeTabIds.length === 0);
  }
  async function closeDeleted(paths: string[], env: WorkspaceEnv | null) {
    if (remote) {
      const isDeleted = (path: string) =>
        paths.some(
          (deleted) =>
            path === deleted || path.startsWith(`${deleted}/`),
        );
      const affected = (space()?.tabs ?? []).filter(
        (tab) =>
          (tab.kind === "editor" || tab.kind === "markdown") &&
          isDeleted(tab.path),
      );
      const dirty = affected.filter(
        (tab) => tab.kind === "editor" && tab.dirty,
      );
      const clean = affected.filter(
        (tab) => !(tab.kind === "editor" && tab.dirty),
      );
      for (const tab of clean) void remoteTabs?.closeTab(tab.id).catch(reportError);
      if (dirty.length > 0) {
        const ok = await new Promise<boolean>((resolve) => {
          setDeletedCloseIds(dirty.map((tab) => tab.id));
          setDeletedCloseResolver(() => resolve);
        });
        if (ok)
          for (const tab of dirty)
            void remoteTabs?.closeTab(tab.id, true).catch(reportError);
      }
      return;
    }
    const target = {
      kind: "deletedPaths",
      env: env ?? { kind: "local" },
      paths,
    } as const;
    await close.request({ ...target, dirty: false });
    await close.request({ ...target, dirty: true });
  }
  return {
    openFile,
    openFileToSide,
    openTerminal,
    pinRepository,
    openGitHistory,
    closeDeleted,
    canReplace,
    openReview,
  };
}

export type AppFiles = AppShortcuts & ReturnType<typeof createAppFiles>;
