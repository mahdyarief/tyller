import type { AppPanes } from "@/app/appPanes";
import { CloseDialog, Prompt } from "@/app/CloseDialog";
import type { ClosePlan } from "@/core/commands";
import { reportError } from "@/app/close";
import { commands } from "@/core/commands";
import { Show } from "solid-js";

/** The questions before a tab or a Space closes. */
export function createAppClosePrompts(app: AppPanes) {
  const {
    close,
    panels,
    workspace,
    pendingSpace,
    setPendingSpace,
    removeSpace,
    pendingTabClose,
    setPendingTabClose,
    remoteTabs,
    deletedCloseResolver,
    deletedCloseIds,
    environment,
    setDeletedCloseResolver,
    setDeletedCloseIds,
  } = app;
  const AppClosePrompts = () => (
    <>
      <CloseDialog
        plan={close.pending()}
        tabs={panels()}
        spaces={workspace()?.spaces}
        onCancel={() => {
          close.cancel();
        }}
        onConfirm={async (optOut) => {
          await close.confirm(optOut);
        }}
      />
      <Show when={pendingSpace()} keyed>
        {(pending) => (
          <Prompt
            plan={{
              target: { kind: "space", spaceId: pending.id },
              closeTabIds: Array.from({ length: pending.tabs }, (_, i) => i),
              leafIds: [],
              dirtyTabIds: [],
              busyLeafIds: [],
              affectedSpaceIds: [],
              closeWindow: false,
            }}
            tabs={[]}
            spaces={workspace()?.spaces}
            onCancel={() => setPendingSpace(null)}
            onConfirm={async () => {
              setPendingSpace(null);
              await removeSpace(pending.id, true);
            }}
          />
        )}
      </Show>
      <Show when={pendingTabClose()}>
        {(() => {
          const { ids, target } = pendingTabClose()!;
          const group = target.kind === "group";
          const files = ids.filter((id) => {
            const tab = panels().find((t) => t.id === id);
            return group || ids.length > 1
              ? tab?.kind === "editor" && tab.dirty
              : tab?.kind !== "terminal";
          });
          const plan: ClosePlan = {
            target,
            closeTabIds: ids,
            leafIds: [],
            dirtyTabIds: files,
            // The host does not say which of a main tab run something.
            busyLeafIds: group
              ? files.length
                ? []
                : [ids[0]]
              : ids.filter((id) => !files.includes(id)),
            affectedSpaceIds: [],
            closeWindow: false,
          };
          return (
            <Prompt
              plan={plan}
              tabs={panels()}
              onCancel={() => setPendingTabClose(null)}
              onConfirm={async (optOut) => {
                setPendingTabClose(null);
                if (optOut) {
                  try {
                    await commands.settingsUpdate(
                      { confirmCloseRunningTerminal: false },
                      true,
                    );
                  } catch (error) {
                    console.error("close-confirmation opt-out failed", error);
                  }
                }
                for (const id of group ? ids.slice(0, 1) : ids)
                  void remoteTabs?.closeTab(id, true, group).catch(reportError);
              }}
            />
          );
        })()}
      </Show>
      <Show when={deletedCloseResolver()}>
        {(() => {
          const ids = deletedCloseIds();
          const plan: ClosePlan = {
            target: {
              kind: "deletedPaths",
              env: environment() ?? { kind: "local" },
              paths: [],
              dirty: false,
            },
            closeTabIds: ids,
            leafIds: [],
            dirtyTabIds: ids,
            busyLeafIds: [],
            affectedSpaceIds: [],
            closeWindow: false,
          };
          return (
            <Prompt
              plan={plan}
              tabs={panels()}
              onCancel={() => {
                deletedCloseResolver()?.(false);
                setDeletedCloseResolver(null);
                setDeletedCloseIds([]);
              }}
              onConfirm={async () => {
                deletedCloseResolver()?.(true);
                setDeletedCloseResolver(null);
                setDeletedCloseIds([]);
              }}
            />
          );
        })()}
      </Show>
    </>
  );
  return AppClosePrompts;
}
