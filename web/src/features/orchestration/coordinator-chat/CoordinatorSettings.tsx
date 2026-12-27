import { Button } from "@/ui/button";
import { Input } from "@/ui/input";
import { createSignal, onSettled, Show } from "solid-js";
import { errorText } from "../approveGroup";
import { moveToRules, rulesBlocked } from "../rules";
import type { WorkerSession } from "../WorkerPanel";

/** The model of the next coordinator, saved on change, and an old start text. */
export function CoordinatorSettings(props: { session: WorkerSession }) {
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
    <fieldset
      aria-label="Coordinator settings"
      class="flex min-w-0 flex-col gap-2 border-l-2 border-koma-border pl-2"
    >
      <div class="flex min-w-0 items-center gap-2">
        <span class="shrink-0">Terminal model</span>
        <Input
          aria-label="Coordinator model"
          aria-description="For the terminal coordinator"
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
      </div>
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
                !session.props.rules ||
                rulesBlocked(session.props.rules) !== undefined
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
    </fieldset>
  );
}
