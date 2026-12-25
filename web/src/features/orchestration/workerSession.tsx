import type { WorkerSessionProps } from "./workerSessionModel";
import { createWorkerSessionState } from "./workerSessionState";
import { createWorkerRequests } from "./workerRequests";
import { createCoordinatorActions } from "./workerCoordinator";
import { createProposalActions } from "./workerProposals";

export type WorkerSession = ReturnType<typeof createSession>;

export function createSession(props: WorkerSessionProps) {
  const state: ReturnType<typeof createWorkerSessionState> = createWorkerSessionState(props, (result) => requests.syncHeldGroup(result));
  const { send, scope, group, key, setConfirmStop, continuing, setContinuing, confirmStop, runs, setRuns, catalog, busy, config, error, shownFor } = state;
  const requests: ReturnType<typeof createWorkerRequests> = createWorkerRequests(props, state);
  const { act, clearGroup } = requests;
  const coordinator: ReturnType<typeof createCoordinatorActions> = createCoordinatorActions(props, state, requests);
  const { openContinue, typeContinue, startContinue, confirmStopRun, startCoordinator, adopt, stopCoordinator, replaceCoordinator, changeApproval, declineProposals, clearTasks, setTaskStatus, endAllow } = coordinator;
  const proposals: ReturnType<typeof createProposalActions> = createProposalActions(state, requests);
  const { approveProposals, saveTeam, loadConfig } = proposals;

  return {
    props,
    scope,
    key,
    send,
    runs,
    setRuns,
    confirmStop,
    setConfirmStop,
    busy,
    config,
    catalog,
    error,
    group,
    shownFor,
    clearGroup,
    continuing,
    openContinue,
    typeContinue,
    closeContinue: () => setContinuing(undefined),
    startContinue,
    act,
    confirmStopRun,
    startCoordinator,
    adopt,
    stopCoordinator,
    replaceCoordinator,
    changeApproval,
    declineProposals,
    clearTasks,
    setTaskStatus,
    endAllow,
    approveProposals,
    saveTeam,
    loadConfig,
    focus: (tabId: number) => {
      if (props.barInPanel) props.close?.(); // it would hide the tab
      props.focus?.(tabId);
    },
    onOpenFile:
      props.onOpenFile &&
      ((path: string) => {
        if (props.barInPanel) props.close?.(); // it would hide the file
        props.onOpenFile?.(path);
      }),
    onOpenWorktree: props.onOpenWorktree,
    worktreeRoot: () => props.worktreeRoot,
    activePane: () => props.activePane,
  };
}
