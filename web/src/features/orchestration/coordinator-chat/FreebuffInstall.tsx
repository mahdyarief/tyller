import { InstallAgent } from "@/features/agents/InstallAgent";
import { canChangeAgents, connectAgentSettings } from "@/features/agents/lib/agentStore";

export function FreebuffInstall(props: { refresh: () => void }) {
  if (!canChangeAgents()) return <p>Ask the host owner to install Freebuff.</p>;
  connectAgentSettings();
  return (
    <div class="flex items-center gap-2 px-2.5">
      Freebuff
      <InstallAgent agent={{id:"freebuff",label:"Freebuff"}} command="freebuff" onChecked={props.refresh} />
    </div>
  );
}
