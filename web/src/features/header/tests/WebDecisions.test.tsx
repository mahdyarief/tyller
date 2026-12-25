import type { PendingPermission } from "@/core/commands";
import { NotificationBell } from "@/features/header/NotificationBell";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@solidjs/testing-library";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const native = vi.hoisted(() => ({
  agentAcknowledge: vi.fn().mockResolvedValue(null),
  agentHooksStatus: vi.fn().mockResolvedValue(false),
  agentDecisionRespond: vi.fn().mockResolvedValue(true),
}));

vi.mock("@/core/commands", () => ({ commands: native }));

beforeEach(() => {
  native.agentAcknowledge.mockClear();
  native.agentDecisionRespond.mockClear();
  native.agentDecisionRespond.mockResolvedValue(true);
});

afterEach(cleanup);

const permission: PendingPermission = {
  requestId: "request-web-1",
  tool: "Bash",
  inputPreview: "rm -rf build",
  suggestions: [],
  at: Date.now(),
};

function openWebDecisions() {
  const onActivate = vi.fn();
  render(() => (
    <NotificationBell
      webDecisions={[{ tabId: 4, leafId: 7, permission }]}
      onActivate={onActivate}
    />
  ));
  fireEvent.click(screen.getByRole("button", { name: "Agent notifications" }));
  return { onActivate };
}

it("sends Allow once for a web decision", async () => {
  openWebDecisions();
  expect(await screen.findByText("Bash needs approval")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Allow once" }));
  await waitFor(() =>
    expect(native.agentDecisionRespond).toHaveBeenCalledWith(
      permission.requestId,
      { behavior: "allow" },
    ),
  );
});

it("sends Deny for a web decision", async () => {
  openWebDecisions();
  fireEvent.click(await screen.findByRole("button", { name: "Deny" }));
  await waitFor(() =>
    expect(native.agentDecisionRespond).toHaveBeenCalledWith(
      permission.requestId,
      { behavior: "deny" },
    ),
  );
});

it("never acknowledges agent history in web mode", async () => {
  openWebDecisions();
  await screen.findByText("Bash needs approval");
  fireEvent.click(screen.getByRole("button", { name: "Allow once" }));
  await waitFor(() => expect(native.agentDecisionRespond).toHaveBeenCalled());
  expect(native.agentAcknowledge).not.toHaveBeenCalled();
});
