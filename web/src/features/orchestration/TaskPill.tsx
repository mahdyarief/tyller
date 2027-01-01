export function TaskPill(props: { label: string }) {
  return <span class="task-pill" data-label={props.label}>{props.label}</span>;
}

const states: Record<string, string> = {
  starting: "Starting",
  planned: "Planned",
  approval: "Waiting for approval",
  in_progress: "Running",
  progress: "Running",
  running: "Running",
  question: "Question",
  manual: "Waiting for input",
  waiting_paste: "Waiting for input",
  reported: "Reported",
  needs_you: "Needs you",
  waiting: "Waiting",
  done: "Finished",
  complete: "Finished",
  failed: "Failed",
  canceled: "Cancelled",
  stopped: "Stopped",
  ended: "Ended",
};

export function workerLabel(status?: string) {
  return status && Object.hasOwn(states, status) ? states[status] : "Worker update";
}
