export const NO_INTEGRATION = "none";

export const FREEBUFF_NOTE =
  "You paste the task yourself: Freebuff takes no task from other programs and may block your account.";

export const AUTOMATIC_NOTE =
  "Do not use this for Freebuff, also not through another command: your account may be blocked.";

export type BriefChoice = "automatic" | "argument" | "flag" | "manual";

export const BRIEFS: { value: BriefChoice; label: string }[] = [
  { value: "automatic", label: "Automatic: Tyller types it in" },
  { value: "argument", label: "With the start command" },
  { value: "flag", label: "After an option" },
  { value: "manual", label: "By hand" },
];

export const BRIEF_HELP: Record<BriefChoice, string> = {
  automatic:
    "Tyller pastes the task once the agent is ready, and presses Enter only when it sees the text.",
  argument: "Most reliable. The task is added to the end of the command.",
  flag: "Most reliable. For agents that take the task after an option such as --prompt.",
  manual: "Tyller shows the task; you paste it and press Enter.",
};

/** "local", "wsl:<distro>" or "ssh:<host>", shown by name. */
export function workspaceName(key: string) {
  if (key === "local") return "This computer";
  const [kind, ...rest] = key.split(":");
  const name = rest.join(":");
  return kind === "wsl"
    ? `WSL: ${name}`
    : kind === "ssh"
      ? `SSH: ${name}`
      : key;
}
