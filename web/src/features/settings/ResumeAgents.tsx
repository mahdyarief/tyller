import { ToggleRow } from "./preferences/PreferenceControls";

export function ResumeAgents() {
  return (
    <ToggleRow
      label="Resume agents after a restart"
      description="A pane whose agent was running reopens that conversation. Its id stays on the tab."
      field="terminalResumeAgents"
    />
  );
}
