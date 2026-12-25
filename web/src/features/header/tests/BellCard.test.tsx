import type { AgentNotification } from "@/core/commands";
import { BellCard } from "@/features/header/BellCard";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@solidjs/testing-library";
import { afterEach, expect, it, vi } from "vitest";

vi.mock("@/core/commands", () => ({ commands: {} }));
afterEach(cleanup);

const returnedAt = Date.now();
const attention: AgentNotification = {
  id: "n1",
  source: "terminal",
  agent: "claude",
  kind: "attention",
  tabId: 2,
  leafId: 3,
  title: "Claude Code needs your input",
  at: returnedAt - 90_000,
  read: false,
  group: "needs",
  muted: false,
};
const finished: AgentNotification = {
  ...attention,
  id: "n2",
  agent: "codex",
  kind: "finished",
  leafId: 4,
  title: "Codex finished",
  group: "new",
  muted: true,
};

it("groups lines, shows a meaningful absence, and routes each pane action", () => {
  const onAcknowledge = vi.fn();
  const onActivate = vi.fn();
  render(() => (
    <BellCard
      history={[attention, finished]}
      entities={[]}
      decisions={[]}
      activeCount={0}
      awaySince={returnedAt - 3_900_000}
      returnedAt={returnedAt}
      pending={false}
      onAcknowledge={onAcknowledge}
      onActivate={onActivate}
    />
  ));
  expect(screen.getByText("While you were away")).toBeDefined();
  expect(screen.getByText("1h 5m")).toBeDefined();

  const needs = within(screen.getByRole("region", { name: "Needs you" }));
  const news = within(screen.getByRole("region", { name: "New" }));
  fireEvent.click(
    needs.getByRole("button", { name: /Claude Code needs input/ }),
  );
  fireEvent.click(needs.getByRole("button", { name: "Dismiss notification" }));
  fireEvent.click(needs.getByRole("button", { name: "Mute pane" }));
  fireEvent.click(news.getByRole("button", { name: "Unmute pane" }));
  expect(onActivate).toHaveBeenCalledWith(2, 3);
  expect(onAcknowledge.mock.calls).toEqual([
    [{ kind: "dismiss", id: "n1" }],
    [{ kind: "mute", tabId: 2, leafId: 3, muted: true }],
    [{ kind: "mute", tabId: 2, leafId: 4, muted: false }],
  ]);
  expect(screen.queryByRole("button", { name: "Skip all" })).toBeNull();
});

it.each([60_000, 200_000])("omits the away line after %ims", (awayFor) => {
  render(() => (
    <BellCard
      history={[attention]}
      entities={[]}
      decisions={[]}
      activeCount={0}
      awaySince={returnedAt - awayFor}
      returnedAt={returnedAt}
      pending={false}
      onAcknowledge={vi.fn()}
      onActivate={vi.fn()}
    />
  ));
  expect(screen.queryByText("While you were away")).toBeNull();
});
