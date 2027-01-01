import type { ChatItem_Serialize } from "@/core/bindings";
import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { afterEach, expect, it, vi } from "vitest";
import { CoordinatorChat } from "../CoordinatorChat";
import { record, reply } from "./fixtures";
import { rows } from "./history";
import { replyStats } from "./ReplyStats";

const request = vi.hoisted(() => vi.fn());
vi.mock("@/core/bindings", () => ({ commands: { coordinatorChat: request } }));
vi.mock("@/core/state", () => ({
  useTopic: () => ({}),
  useStateStreamToken: () => () => "connected",
}));
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  request.mockReset();
});

type Turn = Extract<ChatItem_Serialize, { kind: "turn" }>;
function event(ms: number, state: Turn["state"], stats?: Turn["stats"], reason: string | null = null) {
  const item: Turn = { kind: "turn", state, reason, stats };
  return { ...record(ms, ""), timestampMs: ms, item };
}

const records = [
  event(1, "queued"), event(5000, "running"), event(7000, "awaitingApproval"),
  event(17000, "running", undefined, "review_finished"), record(18000, "Finished"),
  event(41000, "completed", { output: 1200, input: 500, cached: 250, total: 998_211, modelMs: 25000 }),
];
it("excludes queue and approval from duration, and tool time from speed", () => {
  expect(replyStats(rows(records)[0])).toMatchObject({
    duration: "26s", tokens: "998.2K tokens", speed: "48 tok/s",
  });
});
it("keeps old stopped and failed turns, omits unknown and subsecond rates", () => {
  for (const state of ["cancelled", "failed", "completed"] as const) {
    const old = event(5000, state);
    expect(replyStats(rows([old])[0])).toBeUndefined();
    expect(replyStats(rows([event(1000, "running"), old])[0])?.label).toBe("4s");
  }
  expect(replyStats(rows([event(1, "running"), event(999, "completed", { output: 5 })])[0])?.label)
    .toBe("<1s · 5 output");
});
it("shortens totals and falls back to output on older replies", () => {
  for (const [total, text] of [[950, "950 tokens"], [999_960, "1M tokens"], [1_240_000, "1.2M tokens"], [undefined, "20 output"]] as const) {
    expect(replyStats(rows([event(1, "running"), event(4000, "completed", { output: 20, total })])[0])?.tokens).toBe(text);
  }
});
it("shortens long replies to minutes and hours", () => {
  for (const [ms, text] of [[59_600, "1m 0s"], [252_000, "4m 12s"], [3_780_000, "1h 3m"]] as const) {
    expect(replyStats(rows([event(1000, "running"), event(1000 + ms, "completed")])[0])?.duration).toBe(text);
  }
});
it("labels a restarted reply and uses only the known continuation", () => {
  const row = rows([
    event(1, "running"), event(80000, "uncertain"),
    event(90000, "running", undefined, "continuing"),
    event(94000, "completed", { output: 20 }),
  ])[0];
  expect(replyStats(row)?.label).toBe("Since continuation · 4s · 20 output · 5 tok/s including tools");
});
it("shows details to the read-only viewer in /app on tap", async () => {
  const previous = window.location.href;
  window.history.replaceState({}, "", "/app");
  vi.stubGlobal("matchMedia", () => ({ matches: false, addEventListener() {}, removeEventListener() {} }));
  request.mockResolvedValue(reply({ readOnly: true, page: { records, nextBefore: null } }));
  render(() => <CoordinatorChat spaceId="a" activationEpoch={4} />);
  fireEvent.click(await screen.findByLabelText(/998,211 total tokens/));
  expect((await screen.findByRole("tooltip")).textContent).toContain("997,011 input · 250 cached input · 1,200 output");
  expect(request).toHaveBeenCalledTimes(1);
  window.history.replaceState({}, "", previous);
});
