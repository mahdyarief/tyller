// I-owned wrapper: generated bindings stay the wire source; mutating
// workspace commands gain the rendered document's stamp here so existing
// callers never issue a stale action under a newer global stamp. The
// stamp comes from the published workspace view (`stamp` field). Any change on
// the host advances it, so a refused action is sent again under the newer
// stamp. A caller that passes its own `base` handles the conflict itself.
export * from "@/core/bindings";

import type { WorkspaceView_Serialize } from "@/core/bindings";
import {
  type ClosePlan,
  type ClosePlan_Serialize,
  type CloseTarget,
  commands as generated,
  type PaneAction_Deserialize,
  type Stamp,
  type WorkspaceCommand_Deserialize,
  type WorkspaceEnv,
} from "@/core/bindings";
import { errorMessage, TAB_GONE } from "@/core/errorMessage";
import { useTopic } from "@/core/state";
import { type Accessor, createMemo, untrack } from "solid-js";

/** Accessor for the current document stamp, or null before first publish. */
export function useWorkspaceStamp(): Accessor<Stamp | null> {
  const workspace = useTopic("workspace") as {
    value?: WorkspaceView_Serialize;
  };
  return createMemo(() => {
    const stamp = (workspace.value as { stamp?: Stamp } | undefined)?.stamp;
    return stamp ?? null;
  });
}

/**
 * Module-level last-rendered stamp mirror. Mutating helpers below read it
 * untracked at call time; `setRenderedStamp` is called by the workspace
 * projection effect in App/main. Defaults to null (fail closed).
 */
let renderedStamp: Stamp | null = null;
export function renderedWorkspaceStamp(): Stamp | null {
  return renderedStamp;
}
export function setRenderedWorkspaceStamp(stamp: Stamp | null): void {
  renderedStamp = stamp;
}

function requireStamp(): Stamp {
  const stamp = renderedStamp;
  if (!stamp) {
    throw new Error(
      "workspace stamp is not available yet",
    );
  }
  return stamp;
}

/** A restarted host knows neither this page nor its tab ids; the page reloads. */
function forTab<T>(send: (base: Stamp) => Promise<T>) {
  return async (base: Stamp) => {
    try {
      return await send(base);
    } catch (error) {
      throw errorMessage(error) === "Session not found." ? TAB_GONE : error;
    }
  };
}

async function stamped<T>(
  base: Stamp | undefined,
  send: (base: Stamp) => Promise<T>,
  onTab: boolean,
): Promise<T> {
  if (onTab) send = forTab(send);
  if (base) return send(base);
  // Loaded on first use: the settings window never sends these.
  const { sendStamped } = await import("@/core/sendStamped");
  return sendStamped(requireStamp, send, onTab);
}

export const commands = {
  ...generated,
  workspaceCommand(
    command: WorkspaceCommand_Deserialize,
    base?: Stamp,
    options?: Parameters<typeof generated.workspaceCommand>[2],
  ) {
    return stamped(
      base,
      (base) => generated.workspaceCommand(command, base, options),
      "tabId" in command,
    );
  },
  workspacePane(
    tabId: number,
    action: PaneAction_Deserialize,
    base?: Stamp,
    options?: Parameters<typeof generated.workspacePane>[3],
  ) {
    return stamped(
      base,
      (base) => generated.workspacePane(tabId, action, base, options),
      true,
    );
  },
  workspaceSwitchEnvironment(
    spaceId: string,
    env: WorkspaceEnv,
    base?: Stamp,
    options?: Parameters<typeof generated.workspaceSwitchEnvironment>[3],
  ) {
    return generated.workspaceSwitchEnvironment(
      spaceId,
      env,
      base ?? requireStamp(),
      options,
    );
  },
  workspaceClosePlan(target: CloseTarget, options?: Parameters<typeof generated.workspaceClosePlan>[1]) {
    return generated.workspaceClosePlan(target, options) as Promise<ClosePlan>;
  },
  workspaceClose(confirmed: ClosePlan, options?: Parameters<typeof generated.workspaceClose>[1]) {
    const base = (confirmed as ClosePlan_Serialize).base;
    const planned: ClosePlan_Serialize = base === null ? { ...confirmed, base: undefined } : (confirmed as ClosePlan_Serialize);
    const withStamp: ClosePlan_Serialize = planned.base ? planned : { ...planned, base: renderedStamp ?? undefined };
    return generated.workspaceClose(withStamp, options);
  },
};

export { untrack };
