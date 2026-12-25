import {
  commands,
  type ActiveTab_Deserialize,
  type ContextPlan_Serialize,
  type ScmSummary_Serialize,
  type ScmTopics,
  type SidebarView,
  type Tab_Serialize,
  type WorkspaceEnv,
} from "@/core/commands";
import { useStateStreamToken, useTopic } from "@/core/state";
import {
  refreshRemoteScm,
  remoteScmState,
  remoteScmSummarySignal,
} from "@/features/web-remote/remoteScm";
import { createEffect, createMemo, createSignal } from "solid-js";

export function repositorySummary(options: {
  native: boolean;
  remote: boolean;
  spaceId(): string | undefined;
  env(): WorkspaceEnv | undefined;
  root(): string | null;
  cwd(): string | null;
  tab(): Tab_Serialize | undefined;
  hasGitTab(): boolean;
  sidebar(): SidebarView;
  collapsed(): boolean;
  decorations(): boolean;
  showBranch(): boolean;
}) {
  if (options.remote) return remoteRepositorySummary(options);
  if (!options.native) {
    return {
      summary: () => undefined,
      topics: () => undefined,
      error: () => undefined,
      setTarget: async () => false,
      fixed: () => false,
      graphPath: () => null,
      retry: () => {},
    };
  }
  const token = useStateStreamToken();
  const workspaceKey = createMemo(() => {
    const env = options.env();
    return env?.kind === "wsl" ? `wsl:${env.distro}` : "local";
  });
  const [revision, setRevision] = createSignal(0);
  const spaceId = createMemo(options.spaceId);
  const [resolved, setResolved] = createSignal<{
    request: ReturnType<typeof request>;
    plan: ContextPlan_Serialize;
  }>();
  const [pin, setPin] = createSignal<string | null>(null);
  const [error, setError] = createSignal<string>();
  const kind = createMemo(() => options.tab()?.kind);
  const tabPath = createMemo(() => {
    const tab = options.tab();
    if (tab?.kind === "editor") return tab.path;
    if (tab && "repoRoot" in tab && tab.repoRoot) return tab.repoRoot;
    return null;
  });
  const context = createMemo<ActiveTab_Deserialize>(() => {
    const active = kind();
    if (active === "terminal") return { kind: active, cwd: options.cwd() };
    if (active === "editor") return { kind: active, path: tabPath() ?? "" };
    if (
      active === "git-diff" ||
      active === "git-history" ||
      active === "git-commit-file"
    )
      return { kind: active, repoRoot: tabPath() ?? "" };
    // The review shows one repository too, so the Git panel follows it.
    if (active === "review")
      return { kind: "git-history", repoRoot: tabPath() ?? "" };
    return { kind: "other" };
  });
  createEffect(
    () => [spaceId(), workspaceKey(), token(), revision()] as const,
    ([id, key, session]) => {
      let current = true;
      setPin(null);
      if (id && session)
        void commands
          .scmGetTarget(id, key)
          .then((root) => {
            if (current) setPin(root);
          })
          .catch((err) => {
            if (current) setError(String(err));
          });
      return () => {
        current = false;
      };
    },
  );
  const request = createMemo(() => ({
    id: spaceId(),
    key: workspaceKey(),
    session: token(),
    revision: revision(),
    input: {
      enabled: true,
      sidebarCollapsed: options.collapsed(),
      sidebarView: options.sidebar(),
      activeTab: context(),
      explorerGitDecorations: options.decorations(),
      explorerRoot: options.root(),
      hasOpenGitTab: options.hasGitTab(),
      loaded: { hasRepo: false, hasStatus: false, isLoading: false },
    },
  }));
  createEffect(request, (next) => {
    const { id, key, session, input } = next;
    let current = true;
    setError(undefined);
    if (id && session)
      void commands
        .scmPlanContext(id, key, input)
        .then((value) => {
          if (current) setResolved({ request: next, plan: value });
        })
        .catch((err) => {
          if (current) {
            setResolved(undefined);
            setError(String(err));
          }
        });
    else setResolved(undefined);
    return () => {
      current = false;
    };
  });
  // Keep the subscription across same-repository tab switches. Only expose its
  // actions after the planner has confirmed the current context.
  const plan = () =>
    resolved()?.request === request() ? resolved()?.plan : undefined;
  const demand = createMemo(() => {
    const result = resolved();
    if (
      !result ||
      result.request.id !== spaceId() ||
      result.request.key !== workspaceKey() ||
      result.request.session !== token()
    )
      return null;
    return result.plan.live || options.showBranch()
      ? result.plan.summaryPath
      : null;
  });
  const [opened, setOpened] = createSignal<{
    path: string;
    value: ScmTopics | null;
  }>();
  const topics = () => {
    const current = plan(),
      result = opened();
    if (
      !current ||
      (current.summaryPath && result?.path !== current.summaryPath)
    )
      return undefined;
    return result?.value ?? null;
  };
  createEffect(
    () => [demand(), options.env(), spaceId(), token(), revision()] as const,
    ([path, env, , session]) => {
      let current = true;
      setOpened(undefined);
      if (path && session)
        void commands
          .scmOpen(path, env ?? null, session)
          .then((value) => {
            if (current) setOpened({ path, value });
          })
          .catch((err) => {
            if (current) {
              setOpened({ path, value: null });
              setError(String(err));
            }
          });

      return () => {
        current = false;
      };
    },
  );
  const summaryTopic = createMemo(() => opened()?.value?.summaryTopic);
  const store = createMemo(() => {
    const topic = summaryTopic();
    return topic
      ? (useTopic(topic) as { value?: ScmSummary_Serialize })
      : undefined;
  });

  let targetRequest = 0;
  async function setTarget(path: string | null) {
    const id = options.spaceId(),
      key = workspaceKey(),
      session = token();
    if (!id || !session) return false;
    const attempt = ++targetRequest;
    const current = () =>
      attempt === targetRequest &&
      id === options.spaceId() &&
      key === workspaceKey() &&
      session === token();
    const repo = path
      ? topics()?.repoRoot === path
        ? topics()
        : await commands.scmOpen(path, options.env() ?? null, session)
      : null;
    if (!current()) return false;
    if (path && !repo) throw new Error("No Git repository at this path.");
    await commands.scmSetTarget(id, key, repo?.repoId ?? null, session);
    if (!current()) return false;
    setRevision((v) => v + 1);
    return true;
  }
  return {
    summary: () => store()?.value,
    topics,
    error,
    setTarget,
    fixed: () => !!pin(),
    graphPath: () => plan()?.graphPath,
    retry: () => setRevision((v) => v + 1),
  };
}


function remoteRepositorySummary(options: {
  native: boolean;
  remote: boolean;
  spaceId(): string | undefined;
  env(): WorkspaceEnv | undefined;
  root(): string | null;
  cwd(): string | null;
  tab(): Tab_Serialize | undefined;
  hasGitTab(): boolean;
  sidebar(): SidebarView;
  collapsed(): boolean;
  decorations(): boolean;
  showBranch(): boolean;
}) {
  const token = useStateStreamToken();
  const state = () => remoteScmState();
  const [pinned, setPinned] = createSignal<string | null>(null);
  createEffect(
    () => [options.spaceId(), token()] as const,
    ([id, session]) => {
      let current = true;
      setPinned(null);
      if (id && session)
        void commands
          .scmGetTarget(id, "local")
          .then((root) => {
            if (current) setPinned(root);
          })
          .catch(() => {});
      return () => {
        current = false;
      };
    },
  );
  const topics = createMemo(() => {
    const current = state();
    if (current.state === "open") {
      const summary = remoteScmSummarySignal();
      return {
        repoId: current.repoId,
        repoRoot: summary?.repoRoot ?? "",
        summaryTopic: current.summaryTopic,
        filesTopic: current.filesTopic,
      };
    }
    return current.state === "unavailable" ? null : undefined;
  });
  const summary = createMemo(() => remoteScmSummarySignal() ?? undefined);
  const error = createMemo(() => {
    const current = state();
    if (current.state === "error" || current.state === "unavailable")
      return current.message;
    return undefined;
  });
  async function setTarget(path: string | null) {
    const id = options.spaceId();
    const session = token();
    if (!id || !session) return false;
    const repo = path
      ? topics()?.repoRoot === path
        ? topics()
        : await commands.scmOpen(path, options.env() ?? null, session)
      : null;
    if (path && !repo) throw new Error("No Git repository at this path.");
    await commands.scmSetTarget(id, "local", repo?.repoId ?? null, session);
    setPinned(repo?.repoRoot ?? null);
    refreshRemoteScm();
    return true;
  }
  return {
    summary,
    topics,
    error,
    setTarget,
    fixed: () => !!pinned(),
    graphPath: () => remoteScmSummarySignal()?.repoRoot ?? null,
    retry: () => refreshRemoteScm(),
  };
}
