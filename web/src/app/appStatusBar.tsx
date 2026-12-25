import type { AppPanes } from "@/app/appPanes";
import { runPaneAction } from "@/app/appParts";
import { reportError } from "@/app/close";
import { commands, type Tab_Serialize } from "@/core/commands";
import { loadLspStatusPill } from "@/features/lsp";
import { StatusBar } from "@/features/statusbar";
import { dyPrefs } from "@/core/dyPrefs";
import { remoteScmSummarySignal } from "@/features/web-remote/remoteScm";
import { Loading, lazy, Show } from "solid-js";

const LspStatusPill = lazy(loadLspStatusPill, {
  export: "LspStatusPill",
});

// The four remote-only panels share one chunk (`panels.ts`) so their dialog
// chrome is compressed once; each entry still lazy-loads only when used.
const RemoteStatusControls = lazy(
  () => import("@/features/web-remote/panels"),
  { export: "RemoteStatusControls" },
);

const RemoteAccessPill = lazy(() => import("@/features/web-remote/panels"), {
  export: "RemoteAccessPill",
});

const SshStatusItems = lazy(() => import("@/features/ssh/SshStatusItems"), {
  export: "SshStatusItems",
});

function filePath(tab?: Tab_Serialize) {
  if (tab?.kind === "editor" || tab?.kind === "markdown") return tab.path;
  if (tab?.kind !== "git-diff" && tab?.kind !== "git-commit-file") return null;
  return /^([A-Za-z]:|\/|\\)/.test(tab.path)
    ? tab.path
    : `${tab.repoRoot.replace(/[\\/]+$/, "")}/${tab.path}`;
}

/** The bar under the page. */
export function createAppStatusBar(app: AppPanes) {
  const {
    zen,
    drawerMode,
    meta,
    statusFolder,
    viewRoot,
    active,
    paneRuntime,
    sidebar,
    home,
    terminalFeature,
    prefs,
    native,
    remote,
    remoteAccessBridge,
    workspace,
    panelKind,
    toggleUsagePanel,
    repo,
    devServers,
    open,
  } = app;
  const AppStatusBar = () => (
    <Show when={!zen()}>
      <StatusBar
        compact={drawerMode()}
        spaceName={meta()?.name}
        cwd={statusFolder()}
        explorerFolder={viewRoot()}
        filePath={filePath(active())}
        diagnostics={paneRuntime.editor()?.diagnostics?.()}
        onOpenProblems={() => sidebar.openView("problems")}
        onOpenSourceControl={() => sidebar.openView("source-control")}
        lspStatus={
          <Show when={active()?.kind === "editor"}>
            <Loading>
              <LspStatusPill filePath={filePath(active())} />
            </Loading>
          </Show>
        }
        home={home()}
        environment={meta()?.env}
        onWorkspaceChange={(env) => {
          const id = meta()?.id;
          if (id)
            void commands
              .workspaceSwitchEnvironment(id, env)
              .then((ids) => {
                terminalFeature?.dispose(ids);
                return env.kind === "wsl"
                  ? commands.settingsUpdate(
                      { lastWslDistro: env.distro },
                      null,
                    )
                  : null;
              })
              .catch(reportError);
        }}
        onCd={(path) => {
          const terminal = paneRuntime.terminal();
          if (terminal?.cd) void runPaneAction(() => terminal.cd?.(path));
        }}
        privateActive={
          active()?.kind === "terminal" &&
          (active() as Extract<Tab_Serialize, { kind: "terminal" }>).private
        }
        spaceId={meta()?.id}
        sshItems={
          <Loading>
            <SshStatusItems />
          </Loading>
        }
        showResources={dyPrefs().statusBarResourceUsage}
        showHidden={prefs?.value?.showHidden}
        remoteAccess={
          native || remote ? (
            <>
              {native ? (
                <Loading>
                  <RemoteAccessPill
                    bridge={remoteAccessBridge}
                    spaces={workspace()?.spaces}
                  />
                </Loading>
              ) : (
                <Loading>
                  <RemoteStatusControls />
                </Loading>
              )}
              <button
                type="button"
                aria-expanded={panelKind() === "usage" ? "true" : "false"}
                onClick={toggleUsagePanel}
                class="inline-flex h-5 shrink-0 items-center rounded-md border border-koma-border bg-koma-bg px-1.5 text-[11px] text-koma-fg hover:bg-koma-hover focus-visible:outline focus-visible:outline-1 focus-visible:outline-koma-accent"
              >
                Usage
              </button>
            </>
          ) : undefined
        }
        scmSummary={
          !dyPrefs().statusBarGitBranch
            ? null
            : remote
              ? remoteScmSummarySignal()
              : (repo() ?? null)
        }
        gitReadOnly={false}
        devServers={meta()?.id ? (devServers().get(meta()!.id) ?? []) : []}
        onOpenDevUrl={(url) => open({ kind: "preview", url })}
        onError={reportError}
      />
    </Show>
  );
  return AppStatusBar;
}
