import type { ScmSummary_Serialize, WorkspaceEnv } from "@/core/commands";
import { IS_WINDOWS } from "@/core/platform";
import { CwdBreadcrumb } from "@/features/statusbar/CwdBreadcrumb";
import { GitBranchPill } from "@/features/statusbar/GitBranchPill";
import { ResourceUsagePill } from "@/features/statusbar/ResourceUsagePill";
import {
  type SshStatus,
  SshStatusPill,
} from "@/features/statusbar/SshStatusPill";
import { WorkspaceEnvSelector } from "@/features/statusbar/WorkspaceEnvSelector";
import { type Element, Loading, lazy, Show } from "solid-js";

const DevServersPill = lazy(() => import("@/features/statusbar/DevServersPill"), { export: "DevServersPill" });
const DiagnosticsBadge = lazy(() => import("@/features/statusbar/DiagnosticsBadge"), { export: "DiagnosticsBadge" });
const PrivateBadge = lazy(() => import("./PrivateBadge"));

type Diagnostics = { errors: number; warnings: number };

export function StatusBar(props: {
  cwd: string | null;
  filePath?: string | null;
  home: string | null;
  onCd: (path: string) => void;
  showHidden?: boolean;
  environment?: WorkspaceEnv | null;
  onWorkspaceChange?: (env: WorkspaceEnv) => void;
  privateActive: boolean;
  /** Active space id, for scoped remote probes (§3.2). */
  spaceId?: string | null;
  diagnostics?: Diagnostics;
  lspStatus?: Element;
  /** Remote access pill, rendered first in the right cluster (§4.2). */
  remoteAccess?: Element;
  /** Row 149: SCM summary for the active space/workspace (from I's wiring). */
  scmSummary?: ScmSummary_Serialize | null;
  /** Rows 161/162/189: dev-server URLs + SSH state (filtered by I/B). */
  devServers?: readonly (
    | string
    | { port: number; url: string; host: string | null }
  )[];
  sshStatus?: SshStatus | null;
  onOpenDevUrl?(url: string): void;
  onError?(error: unknown): void;
  onOpenProblems?(): void;
  onOpenSourceControl?(): void;
  /** /app/ on a phone: name chip, CPU, branch only (§8.2). */
  compact?: boolean;
  /** /app/: branch label only, no branch popover (§7.3). */
  gitReadOnly?: boolean;
  spaceName?: string | null;
  /** The SSH connections item, first on the left. */
  sshItems?: Element;
  /** Settings > General: resource usage in the status bar. */
  showResources?: boolean;
  /** Folder open in the explorer (storage figures). */
  explorerFolder?: string | null;
}) {
  return (
    <footer
      class="flex shrink-0 items-center justify-between gap-2 bg-koma-panel px-2 text-[11px] text-koma-dim"
      style={{
        height: "calc(1.75rem + env(safe-area-inset-bottom))",
        "padding-bottom": "env(safe-area-inset-bottom)",
      }}
    >
      <div class="flex min-w-0 flex-1 items-center gap-2 overflow-hidden">
        <Show when={IS_WINDOWS && props.onWorkspaceChange}>
          {(onSelect) => (
            <WorkspaceEnvSelector
              environment={props.environment}
              onSelect={(env) => onSelect()(env)}
            />
          )}
        </Show>
        {props.sshItems}
        <CwdBreadcrumb
          cwd={props.cwd}
          filePath={props.filePath}
          home={props.home}
          showHidden={props.showHidden}
          environment={props.environment}
          onCd={props.onCd}
        />
        <Show when={props.scmSummary}>
          {(summary) => (
            <GitBranchPill
              summary={summary()}
              workspace={props.environment}
              onError={props.onError}
              readOnly={props.gitReadOnly}
              onOpenSourceControl={props.onOpenSourceControl}
            />
          )}
        </Show>
        <Loading>
          <DevServersPill
            devServers={props.devServers}
            onOpenUrl={props.onOpenDevUrl}
            onError={props.onError}
          />
        </Loading>
        <SshStatusPill status={props.sshStatus} onError={props.onError} />
        {props.lspStatus}
        <Show when={props.diagnostics}>
          {(counts) => (
            <Loading>
              <DiagnosticsBadge counts={counts()} onOpen={props.onOpenProblems} />
            </Loading>
          )}
        </Show>
        <Show when={props.privateActive}>
          <Loading>
            <PrivateBadge />
          </Loading>
        </Show>
      </div>
      <div class="flex shrink-0 items-center gap-1.5">
        {/* The switcher goes first and never yields space to the others. */}
        {props.remoteAccess}
        <Show when={props.showResources ?? true}>
          <ResourceUsagePill
            folder={props.explorerFolder ?? props.cwd}
            environment={props.environment}
            compact={props.compact}
          />
        </Show>
      </div>
    </footer>
  );
}

