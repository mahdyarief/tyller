import { Button } from "@/ui/button";
import { createEffect, Show } from "solid-js";
import { ApprovalMode } from "./ApprovalMode";
import CoordinatorAccess from "./CoordinatorAccess";
import { CoordinatorChat } from "./CoordinatorChat";
import { PlanApproval } from "./PlanApproval";
import RulesRow from "./RulesRow";
import { SubWorkerLevels } from "./SubWorkerLevels";
import { AllowedNotice } from "./TaskRow";
import type { WorkerSession } from "./WorkerPanel";

export default function CoordinatorPage(props: {
  chat?: boolean;
  focused?: number;
  toggleTasks?: () => void;
  session: WorkerSession;
}) {
  const session = props.session;
  const mcpOff = () => session.catalog()?.mcp === false;
  createEffect(mcpOff, (off) => {
    if (off && !props.chat) void session.loadConfig();
  });
  const showOff = () => mcpOff() && (session.config()?.revision ?? 0) > 0;
  const rules = () => (
    <Show when={session.props.rules}>
      {(place) => <RulesRow session={session} place={place()} />}
    </Show>
  );
  const controls = (part: "access" | "menu" | "rules" | "advanced" | "all" = "all") => part === "rules" ? rules() : (
    <section
      aria-label="Coordinator"
      class="flex min-w-0 flex-col gap-2 empty:hidden"
    >
      <Show when={part !== "advanced"}>
        <CoordinatorAccess session={session} />
        <Show when={part !== "access"}>
          <ApprovalMode
            compact={props.chat}
            approval={session.catalog()?.approval}
            canSetApproval={session.catalog()?.canSetApproval}
            onChange={session.changeApproval}
          />
          <SubWorkerLevels
            levels={session.catalog()?.subWorkerLevels}
            canChange={session.catalog()?.canSetApproval}
            onChange={session.changeSubLevels}
          />
          <PlanApproval
            first={session.catalog()?.planFirst}
            canChange={session.catalog()?.canSetApproval}
            onChange={session.changePlanFirst}
          />
          <AllowedNotice
            allowed={session.catalog()?.allowed}
            canAllow={session.catalog()?.canAllow}
            disabled={session.busy()}
            onEnd={() => void session.endAllow()}
          />
        </Show>
        <Show when={part === "all"}>{rules()}</Show>
      </Show>
      <Show
        when={
          (part === "advanced" && session.catalog()?.mcp != null) ||
          (part === "all" && showOff())
        }
      >
        <div class="flex min-w-0 items-center gap-2">
          <span class="min-w-0 flex-1">
            Let agents use Space tools to start and coordinate workers
          </span>
          <Show when={session.catalog()?.canManage}>
            <Button
              size="sm"
              variant="outline"
              disabled={session.busy()}
              onClick={() => {
                const mcp = mcpOff();
                void session.saveTeam((team) => ({ ...team, mcp }));
              }}
            >
              {mcpOff() ? "Turn on" : "Turn off"}
            </Button>
          </Show>
        </div>
      </Show>
    </section>
  );
  if (!props.chat) return controls();
  // Mobile keyboards can shrink only the visual viewport, leaving 100dvh unchanged.
  let frame!: HTMLDivElement;
  createEffect(
    () => (props.focused ?? 1) > 0,
    (visible) => {
      const viewport = window.visualViewport;
      if (!viewport || !visible) return;
      const updateHeight = () => {
        const room =
          viewport.offsetTop +
          viewport.height -
          frame.getBoundingClientRect().top;
        const keyboard =
          viewport.scale === 1 && viewport.height + 120 < window.innerHeight;
        frame.toggleAttribute("data-keyboard", keyboard);
        frame.style.maxHeight =
          viewport.scale === 1 ? `${Math.max(0, room)}px` : "";
      };
      updateHeight();
      viewport.addEventListener("resize", updateHeight);
      viewport.addEventListener("scroll", updateHeight);
      window.addEventListener("resize", updateHeight);
      return () => {
        viewport.removeEventListener("resize", updateHeight);
        viewport.removeEventListener("scroll", updateHeight);
        window.removeEventListener("resize", updateHeight);
        frame.style.maxHeight = "";
        frame.removeAttribute("data-keyboard");
      };
    },
  );
  return (
    <div ref={frame} class="coordinator-frame h-full min-h-0 min-w-0">
      <CoordinatorChat
        focused={props.focused}
        toggleTasks={props.toggleTasks}
        controls={controls}
        session={session}
        spaceId={session.props.spaceId}
        activationEpoch={session.props.activationEpoch}
      />
    </div>
  );
}
