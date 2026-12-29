import { Button } from "@/ui/button";
import { createSignal, Match, onCleanup, Show, Switch } from "solid-js";
import { errorText } from "./approveGroup";
import {
  AGENTS,
  claudePath,
  createRules,
  findRules,
  type RulesFound,
  type RulesPlace,
  rulesBlocked,
  rulesPath,
  shareRules,
} from "./rules";
import type { WorkerSession } from "./WorkerPanel";

/** A row that opens something else: quieter than the settings above it. */
export const QUIET_ROW =
  "h-auto min-h-7 w-full justify-start gap-3 py-1 font-normal text-koma-fg/80 pointer-coarse:min-h-11";

/** Opens the rules file of the Space, and offers to make it when it is missing. */
export default function RulesRow(props: {
  session: WorkerSession;
  place: RulesPlace;
}) {
  const [asked, setAsked] = createSignal<{
    place: RulesPlace;
    found: RulesFound;
  }>();
  const [line, setLine] = createSignal("");
  const [error, setError] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  // Solid may batch two clicks before the disabled state is committed.
  let working = false;
  let alive = true;
  onCleanup(() => {
    alive = false;
  });
  const blocked = () => rulesBlocked(props.place);
  const open = (path: string) => {
    // A reply after a Space switch must not open the file there.
    if (alive) props.session.onOpenFile?.(path);
  };
  async function run(work: () => Promise<void>) {
    if (working) return;
    working = true;
    setBusy(true);
    setError("");
    setLine("");
    try {
      await work();
    } catch (e) {
      setAsked(undefined);
      setError(errorText(e));
    } finally {
      working = false;
      setBusy(false);
    }
  }
  const press = () =>
    run(async () => {
      const place = props.place;
      const found = await findRules(place);
      setAsked(undefined);
      if (found.kind === "open") {
        setLine(found.notice ?? "");
        // Opening closes a panel that covers the page, and the line with it.
        if (found.notice && props.session.props.barInPanel)
          setAsked({ place, found });
        else open(found.path);
      } else if (place.canWrite) setAsked({ place, found });
      else if (found.kind === "create")
        setLine("This folder has no AGENTS.md yet.");
      else open(await claudePath(place));
    });
  const openClaude = (place: RulesPlace) =>
    run(async () => {
      const path = await claudePath(place);
      setAsked(undefined);
      open(path);
    });
  const change = (place: RulesPlace, work: () => Promise<void>) =>
    run(async () => {
      await work();
      setAsked(undefined);
      open(rulesPath(place, AGENTS));
    });
  const found = <K extends RulesFound["kind"]>(kind: K) => {
    const ask = asked();
    return ask?.found.kind === kind
      ? { place: ask.place, ...(ask.found as Extract<RulesFound, { kind: K }>) }
      : undefined;
  };
  const Cancel = () => (
    <Button
      variant="outline"
      disabled={busy()}
      onClick={() => setAsked(undefined)}
    >
      Cancel
    </Button>
  );

  return (
    <div class="flex min-w-0 flex-col gap-2 [&>:not(button)]:mx-2.5">
      {/* The reason it is off stays readable, so only the name fades. */}
      <Button
        variant="ghost"
        class={`${QUIET_ROW} group disabled:opacity-100`}
        aria-label="Rules"
        aria-describedby="agents-rules-hint"
        disabled={busy() || !!blocked()}
        onClick={() => void press()}
      >
        <span class="group-disabled:opacity-50">Rules</span>
        <span id="agents-rules-hint" class="ml-auto min-w-0 text-right text-[11px]/4 whitespace-normal text-koma-dim">
          {blocked() ?? "For every agent in this Space"}
        </span>
      </Button>
      <Show when={asked()}>
        <div
          role="group"
          aria-label="Rules file"
          class="flex min-w-0 flex-col gap-2 border-l-2 border-koma-accent pl-2"
        >
          <Switch>
            <Match when={found("create")}>
              {(ask) => (
                <>
                  <p class="break-words">
                    {ask().claude
                      ? "Create two files in this folder? AGENTS.md holds the rules. CLAUDE.md holds the line @AGENTS.md, so Claude reads them too."
                      : "Create AGENTS.md in this folder? CLAUDE.md already points to it and does not change."}
                  </p>
                  <div class="flex flex-wrap gap-2">
                    <Button
                      disabled={busy()}
                      onClick={() => {
                        const { place, claude } = ask();
                        void change(place, () => createRules(place, claude));
                      }}
                    >
                      Create
                    </Button>
                    <Cancel />
                  </div>
                </>
              )}
            </Match>
            <Match when={found("share")}>
              {(ask) => (
                <>
                  <p class="break-words">
                    Only Claude reads CLAUDE.md. "Share with all agents" moves
                    its content unchanged to a new AGENTS.md, and CLAUDE.md
                    becomes the line @AGENTS.md.
                  </p>
                  <div class="flex flex-wrap gap-2">
                    <Button
                      variant="outline"
                      disabled={busy()}
                      onClick={() => void openClaude(ask().place)}
                    >
                      Open CLAUDE.md
                    </Button>
                    <Button
                      disabled={busy()}
                      onClick={() => {
                        const seen = ask();
                        void change(seen.place, () =>
                          shareRules(seen.place, seen),
                        );
                      }}
                    >
                      Share with all agents
                    </Button>
                    <Cancel />
                  </div>
                </>
              )}
            </Match>
            <Match when={found("claudeOnly")}>
              {(ask) => (
                <>
                  <p class="break-words">{ask().reason}</p>
                  <div class="flex flex-wrap gap-2">
                    <Button
                      disabled={busy()}
                      onClick={() => void openClaude(ask().place)}
                    >
                      Open CLAUDE.md
                    </Button>
                    <Cancel />
                  </div>
                </>
              )}
            </Match>
            <Match when={found("open")}>
              {(ask) => (
                <>
                  <p class="break-words">{ask().notice}</p>
                  <div class="flex flex-wrap gap-2">
                    <Button onClick={() => open(ask().path)}>
                      Open AGENTS.md
                    </Button>
                  </div>
                </>
              )}
            </Match>
          </Switch>
        </div>
      </Show>
      <Show when={line() && !asked()}>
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
