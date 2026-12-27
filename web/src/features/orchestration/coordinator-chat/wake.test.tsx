// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { afterEach, expect, it, vi } from "vitest";
import { WakeSettings, wakeLabel } from "./Wake";
import { record } from "./fixtures";

afterEach(cleanup);
function panel(canManage: boolean, enabled = false, paused: string | null = null) {
  const request = vi.fn().mockResolvedValue({ kind: "changed" });
  const refresh = vi.fn();
  render(() => (
    <WakeSettings
      status={{ enabled, paused, hourly: 12, daily: 48, hourUsed: 3, dayUsed: 5, canManage }}
      canAssign={canManage}
      generation={2}
      disabled={false}
      tasks={[
        { id: 3, title: "Check", revision: 4, status: "planned" },
        { id: 4, title: "Closed", revision: 5, status: "done" },
      ]}
      request={request}
      refresh={refresh}
    />
  ));
  return { request, refresh };
}
it("shows usage and pause to viewers without spending controls", () => {
  panel(false, true, "Login required");
  expect(screen.getByText(/paused · Login required/).textContent).toContain("3 of 12");
  expect(screen.queryByText("Apply")).toBeNull();
  expect(screen.queryByText(/Assign #/)).toBeNull();
});
it("requires an explicit opt-in and submits the chosen limits", async () => {
  const { request, refresh } = panel(true);
  fireEvent.click(screen.getByLabelText("Enable automatic turns"));
  fireEvent.input(screen.getByLabelText("Per hour"), { target: { value: "7" } });
  fireEvent.click(screen.getByText("Apply"));
  await waitFor(() => expect(refresh).toHaveBeenCalledOnce());
  expect(request).toHaveBeenCalledWith({
    kind: "configureWake", enabled: true, hourly: 7, daily: 48, generation: 2,
  });
});
it("assigns only open tasks at the displayed revision", async () => {
  const { request, refresh } = panel(true, true);
  expect(screen.queryByText(/Assign #4/)).toBeNull();
  fireEvent.click(screen.getByText(/Assign #3/));
  await waitFor(() => expect(refresh).toHaveBeenCalledOnce());
  expect(request).toHaveBeenCalledWith({ kind: "assignWake", task: 3, revision: 4, generation: 2 });
});
it("uses host provenance to mark automatic turns", () => {
  const item = { kind: "user" as const, text: "Automatic turn", fingerprint: "fixture" };
  expect(wakeLabel({ ...record(1, ""), item })).toBeUndefined();
  expect(wakeLabel({ ...record(1, ""), item, source: "automatic" })).toBe("Automatic turn");
});

it("allows the manager to opt out of delegated reviews separately",async()=>{
 const request=vi.fn().mockResolvedValue({kind:"changed"});
 render(()=><WakeSettings status={{follow:{enabled:true,pending:[]},enabled:false,paused:null,hourly:12,daily:48,hourUsed:0,dayUsed:0,canManage:true}} canAssign generation={1} disabled={false} request={request} refresh={vi.fn()}/>);
 fireEvent.click(screen.getByLabelText("Automatically review delegated worker reports"));
 await waitFor(()=>expect(request).toHaveBeenCalledWith({kind:"configureFollow",enabled:false,generation:1}));
});
