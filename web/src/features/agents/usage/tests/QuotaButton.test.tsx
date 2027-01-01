import { cleanup, fireEvent, render } from "@solidjs/testing-library";
import { createSignal, flush, Show } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";
import { QuotaButton, quotaEntries } from "../QuotaButton";
import UsagePanel, { type UsageSnapshot } from "../UsagePanel";
import { REFRESH_MS } from "../usageDisplay";
import { createUsageSource, type UsageRequest } from "../usageSource";

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

function fixture(): UsageSnapshot {
  const at = Date.now();
  const window = (usedPercent: number, label = "", windowMinutes = 300) => ({
    usedPercent,
    label,
    windowMinutes,
    at,
    resetsAt: at + REFRESH_MS * 2,
  });
  const base = { installed: true, auth: "Authenticated", version: null };
  return {
    enabled: false,
    partial: false,
    updatedAt: at,
    rows: [],
    clients: [
      {
        ...base,
        provider: "codex",
        name: "Codex",
        quotas: [window(5), window(11, "", 10080)],
      },
      {
        ...base,
        provider: "claude",
        name: "Claude",
        quotas: [window(20), window(100, "Fable", 10080)],
      },
      { ...base, provider: "agy", name: "agy", quotas: [window(85, "Gemini 5-hour")] },
      { ...base, provider: "commandcode", name: "CommandCode", quotas: [window(30, "Pro, $21.00 left")] },
    ],
  };
}

it("chooses the highest live percentage and names only model-specific windows", () => {
  const { clients } = fixture();
  expect(
    quotaEntries(clients, Date.now(), false).map((e) => [
      e.provider,
      e.used,
      e.model,
    ]),
  ).toEqual([
    ["agy", 85, ""],
    ["claude", 100, "Fable"],
    ["codex", 11, ""],
    ["commandcode", 30, ""],
  ]);
  clients[0].auth = "NotAuthenticated";
  clients[1].quotas[1].resetsAt = Date.now();
  clients[2].quotaNote = "Rate limited";
  expect(
    quotaEntries(clients, Date.now(), false).map((e) => [e.used, e.old]),
  ).toEqual([
    [85, true],
    [20, false],
    [30, false],
  ]);
});

function mount(request: UsageRequest) {
  return render(() => {
    const [open, setOpen] = createSignal(false);
    const source = createUsageSource(() => "space", request, open);
    return (
      <>
        <QuotaButton
          source={source}
          expanded={open()}
          toggle={() => setOpen(!open())}
        />
        <Show when={open()}>
          <UsagePanel
            source={source}
            spaceId="space"
            remote={false}
            request={request}
            close={() => setOpen(false)}
          />
        </Show>
      </>
    );
  });
}

it("shares one read with the panel, marks failures and clears denied readings", async () => {
  vi.useFakeTimers();
  const request = vi
    .fn<UsageRequest>()
    .mockResolvedValueOnce(fixture())
    .mockRejectedValueOnce(new Error("offline"))
    .mockRejectedValueOnce(new Error("permission denied"));
  const view = mount(request);
  await vi.advanceTimersByTimeAsync(0);
  flush();
  const button = view.getByRole("button", {
    name: /Claude, Fable 7-day window, 100% used, resets/,
  });
  expect(button.title).toBe(button.getAttribute("aria-label"));
  fireEvent.click(button);
  flush();
  expect(view.getByRole("heading", { name: "Usage" })).toBeTruthy();
  expect(request).toHaveBeenCalledTimes(1);
  await vi.advanceTimersByTimeAsync(REFRESH_MS);
  flush();
  expect(button.title).toContain("old reading");
  expect(button.textContent).toContain("100%");
  await vi.advanceTimersByTimeAsync(REFRESH_MS);
  flush();
  expect(button.textContent).toBe("Usage");
  expect(view.getByText("Access denied")).toBeTruthy();
});

it("retires an expired window without waiting for another read", async () => {
  vi.useFakeTimers();
  const data = fixture();
  data.clients[1].quotas[1].resetsAt = Date.now() + 1000;
  const request = vi.fn<UsageRequest>().mockResolvedValue(data);
  const view = mount(request);
  await vi.advanceTimersByTimeAsync(0);
  flush();
  const button = view.getByRole("button");
  expect(button.title).toContain("Fable");
  await vi.advanceTimersByTimeAsync(1000);
  flush();
  expect(button.title).not.toContain("Fable");
  expect(button.title).toContain("20% used");
  expect(request).toHaveBeenCalledTimes(1);
});

it("hides a cached signed-out reading and keeps an old provider result on failure", async () => {
  vi.useFakeTimers();
  const next = fixture();
  next.clients[0].quotaNote = "Codex is not signed in. Run codex login once.";
  next.clients[1].quotaNote = "Claude did not answer in time.";
  next.clients[1].quotas = [];
  const request = vi
    .fn<UsageRequest>()
    .mockResolvedValueOnce(fixture())
    .mockResolvedValueOnce(next);
  const view = mount(request);
  await vi.advanceTimersByTimeAsync(0);
  flush();
  await vi.advanceTimersByTimeAsync(REFRESH_MS);
  flush();
  const button = view.getByRole("button");
  expect(button.title).not.toContain("Codex");
  expect(button.title).toMatch(/Fable .*100% used.*old reading/);
});
