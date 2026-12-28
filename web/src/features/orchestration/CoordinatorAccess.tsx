import { Select } from "@/ui/select";
import type { WorkerSession } from "./WorkerPanel";

const choices = [
  { value: "full", label: "Full access" },
  { value: "limited", label: "Limited" },
];

export default function CoordinatorAccess(props: { session: WorkerSession }) {
  const session = props.session;
  const mode = () => session.catalog()?.access ?? "full";
  return (
    <div class="flex min-w-0 flex-col gap-1">
      <div class="flex min-w-0 items-center gap-2">
        <span class="min-w-0 flex-1">Access</span>
        <Select
          label="Access"
          value={mode()}
          options={choices}
          disabled={!session.catalog()?.canManage || session.busy()}
          onChange={(value) => {
            if (value === "limited" || value === "full") {
              void session.saveTeam((team) => ({ ...team, access: value }));
            }
          }}
        />
      </div>
      <p class="text-xs text-koma-dim">
        {mode() === "limited"
          ? "The Coordinator uses only approved Space tools and follows your approval rules."
          : "The Coordinator can read files, run commands and use the network as you."}
      </p>
    </div>
  );
}
