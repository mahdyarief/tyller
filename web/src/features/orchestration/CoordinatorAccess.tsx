import { SettingSelect } from "./SettingSelect";
import type { WorkerSession } from "./WorkerPanel";

const choices = [
  { value: "full", label: "Full access" },
  { value: "limited", label: "Limited" },
] as const;

export default function CoordinatorAccess(props: { session: WorkerSession }) {
  const session = props.session;
  const mode = () => session.catalog()?.access ?? "full";
  return (
    <SettingSelect
      label="Access"
      value={mode()}
      options={choices}
      disabled={!session.catalog()?.canManage || session.busy()}
      onChange={(access) => void session.saveTeam((team) => ({ ...team, access }))}
      note={mode() === "limited"
        ? "Only approved tools, under your approval rules."
        : "Can use files, commands and the network as you."}
    />
  );
}
