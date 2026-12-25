import { agentSettings, enabledAgentProfiles } from "@/features/agents";
import { Button } from "@/ui/button";
import { Icon } from "@/ui/Icon";
import { Input } from "@/ui/input";
import { MenuItem } from "@/ui/menu-items";
import { DropdownMenu } from "@/ui/menu-popup";
import { MoreHorizontalIcon } from "@hugeicons/core-free-icons";
import { createEffect, createSignal, onSettled, Show } from "solid-js";
import { TrustHint } from "./AgentSelect";
import { errorText } from "./approveGroup";
import { PasteText, pasteHint } from "./PasteText";
import { moveToRules, rulesBlocked } from "./rules";
import RulesRow from "./RulesRow";
import StartCoordinator, {
  ApprovalMode,
  agentCommandFor,
} from "./StartCoordinator";
import {
  AllowedNotice,
  coordinatorReachNotice,
  createMinuteClock,
  formatTaskTime,
  pasteStateLine,
} from "./TaskRow";
import type { WorkerSession } from "./WorkerPanel";

const DONE_RUNS = new Set([
  "done",
  "failed",
  "stopped",
  "ended",
  "unknown",
  "complete",
]);

export function CoordinatorRow(props: {
  session: WorkerSession;
  /** The start text beside this row has its own button that opens the tab. */
  pasting?: boolean;
  onSettings: () => void;
}) {
  const session = props.session;
  const now = createMinuteClock();
  const [confirm, setConfirm] = createSignal<"stop" | "replace">();
  const state = () => session.catalog()?.coordinatorState;
  const legacy = () => !state() && session.catalog()?.coordinator !== undefined;
  const live = () => (state() ? state()!.state === "running" : legacy());
  const name = () =>
    state()?.name ?? session.catalog()?.coordinatorName ?? "coordinator";
  const time = () => {
    const startedAt = state()?.startedAt;
    if (!startedAt) return "";
    return formatTaskTime(startedAt, now(), state()?.state === "running");
  };
  const line = () => {
    if (!state()) {
      const named = session.catalog()?.coordinatorName;
      return named ? `Coordinator · ${named}` : "";
    }
    return [name(), state()!.state, time()].filter(Boolean).join(" · ");
  };
  const profiles = () => enabledAgentProfiles(agentSettings());
  const targetProvider = () =>
    state()?.provider ??
    session.catalog()?.lastProvider ??
    profiles()[0]?.id ??
    "";
  const targetCommand = () =>
    agentCommandFor(profiles().find((agent) => agent.id === targetProvider()));
  const canStop = () => state()?.canStop === true;
  const canResume = () =>
    state()?.state === "ended" && state()?.canResume === true;
  const tabId = () => state()?.tabId;
  const canManage = () => session.catalog()?.canManage === true;

  return (
    <div class="flex min-w-0 flex-col gap-2">
      <div class="flex min-w-0 items-center gap-2">
        <span class="min-w-0 flex-1 truncate" title={line()}>
          {line()}
        </span>
        <Show when={live() && tabId() !== undefined && !props.pasting}>
          <Button
            variant="outline"
            disabled={session.busy()}
            onClick={() => {
              const id = tabId();
              if (id !== undefined) session.focus(id);
            }}
          >
            Open tab
          </Button>
        </Show>
        <Show when={canResume()}>
          <Button
            disabled={session.busy() || !targetProvider()}
            onClick={() =>
              void session.startCoordinator(
                targetProvider(),
                targetCommand(),
                true,
              )
            }
          >
            Resume
          </Button>
        </Show>
        <DropdownMenu
          label="More: coordinator"
          align="end"
          trigger={({ id, triggerId, open, toggle, onKeyDown }) => (
            <Button
              id={triggerId}
              variant="ghost"
              size="icon-sm"
              aria-haspopup="menu"
              aria-expanded={open() ? "true" : "false"}
              aria-controls={open() ? id : undefined}
              aria-label="More: coordinator"
              disabled={session.busy()}
              onClick={toggle}
              onKeyDown={onKeyDown}
            >
              <Icon icon={MoreHorizontalIcon} size={16} strokeWidth={1.5} />
            </Button>
          )}
        >
          {() => (
            <>
              <MenuItem
                class="min-h-7 py-0 text-xs"
                onSelect={props.onSettings}
              >
                Coordinator settings
              </MenuItem>
              <Show when={session.catalog()?.mcp !== false}>
                <MenuItem
                  class="min-h-7 py-0 text-xs"
                  disabled={!canManage() || session.activePane() === undefined}
                  onSelect={() => {
                    const pane = session.activePane();
                    if (pane !== undefined)
                      void session.act({ kind: "bindCoordinator", pane });
                  }}
                >
                  Use current terminal
                </MenuItem>
              </Show>
              <Show when={live()}>
                <MenuItem
                  class="min-h-7 py-0 text-xs"
                  disabled={!canStop()}
                  onSelect={() => setConfirm("stop")}
                >
                  Stop...
                </MenuItem>
                <MenuItem
                  class="min-h-7 py-0 text-xs"
                  disabled={!canStop()}
                  onSelect={() => setConfirm("replace")}
                >
                  Replace...
                </MenuItem>
                <MenuItem
                  class="min-h-7 py-0 text-xs"
                  disabled={session.catalog()?.canManage === false}
                  onSelect={() =>
                    void session.act({ kind: "bindCoordinator", pane: null })
                  }
                >
                  Unbind
                </MenuItem>
              </Show>
            </>
          )}
        </DropdownMenu>
      </div>
      <Show when={confirm() === "stop"}>
        <div
          role="group"
          aria-label="Confirm stop coordinator"
          class="flex flex-col gap-1 border-l-2 border-destructive pl-2 text-xs"
        >
          <p class="break-words">
            Stop {name()}? Running workers keep running and you control them.
          </p>
          <div class="flex flex-wrap gap-2">
            <Button
              variant="destructive"
              disabled={session.busy() || tabId() === undefined}
              onClick={() => {
                const id = tabId();
                setConfirm(undefined);
                if (id !== undefined) void session.stopCoordinator(id);
              }}
            >
              Confirm stop
            </Button>
            <Button
              variant="outline"
              disabled={session.busy()}
              onClick={() => setConfirm(undefined)}
            >
              Cancel
            </Button>
          </div>
        </div>
      </Show>
      <Show when={confirm() === "replace"}>
        <div
          role="group"
          aria-label="Confirm replace coordinator"
          class="flex flex-col gap-1 border-l-2 border-destructive pl-2 text-xs"
        >
          <p class="break-words">
            Replace {name()}? Running workers keep running and you control them.
          </p>
          <TrustHint
            agents={[targetProvider()]}
            asked={session.catalog()?.trustAsked}
          />
          <div class="flex flex-wrap gap-2">
            <Button
              variant="destructive"
              disabled={session.busy() || tabId() === undefined}
              onClick={() => {
                const id = tabId();
                setConfirm(undefined);
                if (id !== undefined)
                  void session.replaceCoordinator(
                    id,
                    targetProvider(),
                    targetCommand(),
                  );
              }}
            >
              Confirm replace
            </Button>
            <Button
              variant="outline"
              disabled={session.busy()}
              onClick={() => setConfirm(undefined)}
            >
              Cancel
            </Button>
          </div>
        </div>
      </Show>
    </div>
  );
}

/** The model of the next coordinator, saved on change, and an old start text. */
function CoordinatorSettings(props: { session: WorkerSession }) {
  const session = props.session;
  onSettled(() => void session.loadConfig());
  const stored = () => session.config()?.coordinator;
  const disabled = () =>
    session.busy() || !session.config() || !session.catalog()?.canManage;
  const text = () => stored()?.instructions?.trim();
  const [moving, setMoving] = createSignal(false);
  const [line, setLine] = createSignal("");
  const [error, setError] = createSignal("");
  let working = false;
  async function move() {
    const place = session.props.rules;
    const moved = stored()?.instructions;
    if (working || !place || !moved) return;
    working = true;
    setMoving(true);
    setError("");
    try {
      setLine((await moveToRules(place, moved)) ?? "");
      // Kept when another window changed it meanwhile.
      await session.saveTeam((team) =>
        team.coordinator?.instructions === moved
          ? {
              ...team,
              coordinator: { ...team.coordinator, instructions: undefined },
            }
          : team,
      );
    } catch (e) {
      setError(errorText(e));
    } finally {
      working = false;
      setMoving(false);
    }
  }
  return (
    <div
      role="group"
      aria-label="Coordinator settings"
      class="flex min-w-0 flex-col gap-2 border-l-2 border-koma-border pl-2"
    >
      <label class="flex min-w-0 items-center gap-2">
        <span class="shrink-0">Model</span>
        <Input
          aria-label="Coordinator model"
          class="min-w-0 flex-1"
          value={stored()?.model ?? ""}
          disabled={disabled()}
          onChange={(e) => {
            const model = e.currentTarget.value || undefined;
            void session.saveTeam((team) => ({
              ...team,
              coordinator: { ...team.coordinator, model },
            }));
          }}
        />
      </label>
      <Show when={text()}>
        <div class="flex min-w-0 flex-col items-start gap-1">
          <p class="break-words text-koma-dim">
            Start text, still used. The rules now live in AGENTS.md.
          </p>
          <p class="max-h-40 w-full select-text overflow-y-auto whitespace-pre-wrap break-words">
            {text()}
          </p>
          <Show when={session.props.rules?.canWrite}>
            <Button
              size="sm"
              variant="outline"
              disabled={
                disabled() ||
                moving() ||
                rulesBlocked(session.props.rules!) !== undefined
              }
              onClick={() => void move()}
            >
              Move to rules
            </Button>
          </Show>
        </div>
      </Show>
      <Show when={line()}>
        <p role="status" class="break-words text-koma-dim">
          {line()}
        </p>
      </Show>
      <Show when={error()}>
        <p role="alert" class="select-text break-words text-destructive">
          {error()}
        </p>
      </Show>
    </div>
  );
}

export default function CoordinatorPage(props: {
  session: WorkerSession;
  start: (provider: string, command: string) => void | Promise<void>;
  adopt: (tabId: number, pane: number) => void | Promise<void>;
}) {
  const session = props.session;
  const [settingsOpen, setSettingsOpen] = createSignal(false);
  const toggleSettings = () => setSettingsOpen((open) => !open);
  const state = () => session.catalog()?.coordinatorState;
  const present = () =>
    !!state() || session.catalog()?.coordinator !== undefined;
  const live = () => (state() ? state()?.state === "running" : present());
  const canStart = () => {
    const result = session.catalog();
    return !!result && (result.canStart ?? result.canManage ?? true);
  };
  const pasteLine = () => pasteStateLine(state()?.pasteState);
  const typing = () => state()?.pasteState === "typing";
  const pasteTab = () =>
    state()?.state === "running" ? state()?.tabId : undefined;
  const reachText = () => coordinatorReachNotice(state());
  const stillRunning = () =>
    session.runs().some((run) => !DONE_RUNS.has(run.status));
  const mcpOff = () => session.catalog()?.mcp === false;
  createEffect(mcpOff, (off) => {
    if (off) void session.loadConfig();
  });
  // A Space without a stored team is off too, but its first Start turns it on.
  const showOff = () =>
    mcpOff() && (present() || (session.config()?.revision ?? 0) > 0);

  return (
    <section aria-label="Coordinator" class="flex min-w-0 flex-col gap-2">
      <Show when={present()}>
        <CoordinatorRow
          session={session}
          pasting={!!state()?.paste && !typing() && pasteTab() !== undefined}
          onSettings={toggleSettings}
        />
      </Show>
      <Show when={reachText()}>
        {(line) => (
          <p
            role="status"
            aria-live="polite"
            class="min-w-0 break-words text-koma-dim"
          >
            {line()}
          </p>
        )}
      </Show>
      <Show
        when={
          state()?.state === "ended" &&
          state()?.canResume === true &&
          stillRunning()
        }
      >
        <p class="break-words text-koma-dim">
          Workers still running from before are not picked up again.
        </p>
      </Show>
      <Show when={pasteLine() || state()?.paste}>
        <div class="flex min-w-0 flex-col items-start gap-1">
          <Show
            when={pasteLine()}
            fallback={
              <p class="break-words text-koma-dim">
                {pasteHint(state()?.name ?? "coordinator", "start text")}
              </p>
            }
          >
            {(line) => (
              <p
                role="status"
                aria-live="polite"
                class="break-words text-koma-dim"
              >
                {line()}
              </p>
            )}
          </Show>
          <Show when={state()?.paste}>
            {(paste) => (
              <PasteText
                text={paste()}
                tabId={pasteTab()}
                focus={session.focus}
                typing={typing()}
              />
            )}
          </Show>
        </div>
      </Show>
      {/* Until the host has answered, nobody was refused anything. */}
      <Show when={!live() && !!session.catalog()}>
        <StartCoordinator
          agents={session.props.agents ?? []}
          canStart={canStart()}
          lastProvider={
            session.catalog()?.lastProvider ??
            session.config()?.coordinator?.provider
          }
          added={session.catalog()?.added}
          trustAsked={session.catalog()?.trustAsked}
          busy={session.busy()}
          start={props.start}
          adopt={props.adopt}
          settingsOpen={settingsOpen()}
          onSettings={present() ? undefined : toggleSettings}
        />
      </Show>
      <Show when={settingsOpen()}>
        <CoordinatorSettings session={session} />
      </Show>
      <Show when={session.props.rules}>
        {(place) => <RulesRow session={session} place={place()} />}
      </Show>
      <Show when={showOff()}>
        <div class="flex min-w-0 items-center gap-2">
          <span class="min-w-0 flex-1">Agent commands are off</span>
          <Show when={session.catalog()?.canManage}>
            <Button
              size="sm"
              variant="outline"
              disabled={session.busy()}
              onClick={() =>
                void session.saveTeam((team) => ({ ...team, mcp: true }))
              }
            >
              Turn on
            </Button>
          </Show>
        </div>
      </Show>
      <ApprovalMode
        approval={session.catalog()?.approval}
        canSetApproval={session.catalog()?.canSetApproval}
        onChange={session.changeApproval}
      />
      <AllowedNotice
        allowed={session.catalog()?.allowed}
        canAllow={session.catalog()?.canAllow}
        disabled={session.busy()}
        onEnd={() => void session.endAllow()}
      />
    </section>
  );
}
