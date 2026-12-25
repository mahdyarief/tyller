import { OtherHostsInBrowser } from "@/features/settings/RemoteSection";
import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { flush } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { narrowPage } from "./narrow";

vi.mock("@/ui/toast", () => ({ toast: { error: vi.fn() } }));

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

beforeEach(() => {
  localStorage.clear();
});

it("lists, opens and removes a saved host", async () => {
  localStorage.setItem(
    "tyller.otherHosts",
    JSON.stringify([{ origin: "https://a.tailnet.ts.net", label: "A" }]),
  );
  const open = vi.fn();
  vi.stubGlobal("open", open);
  const ui = render(() => <OtherHostsInBrowser />);
  flush();
  expect(ui.getByText("A")).toBeTruthy();
  expect(ui.getByText("https://a.tailnet.ts.net")).toBeTruthy();
  fireEvent.click(ui.getByRole("button", { name: "Open" }));
  expect(open).toHaveBeenCalledWith("https://a.tailnet.ts.net/app/", "_blank");
  fireEvent.click(ui.getByRole("button", { name: "Remove" }));
  flush();
  expect(screen.queryByText("A")).toBeNull();
  vi.unstubAllGlobals();
});

it("opens, copies and removes a host from one menu at phone width", async () => {
  narrowPage();
  localStorage.setItem(
    "tyller.otherHosts",
    JSON.stringify([{ origin: "https://a.tailnet.ts.net", label: "A" }]),
  );
  const ui = render(() => <OtherHostsInBrowser />);
  flush();
  expect(ui.queryByRole("button", { name: "Remove" })).toBeNull();
  fireEvent.click(ui.getByRole("button", { name: "More for A" }));
  flush();
  const remove = await screen.findByRole("menuitem", { name: "Remove" });
  expect(
    screen.getAllByRole("menuitem").map((item) => item.textContent),
  ).toEqual(["Open", "Copy address", "Remove"]);
  fireEvent.click(remove);
  flush();
  expect(ui.queryByText("A")).toBeNull();
  vi.unstubAllGlobals();
});

it("adds a host from the form and shows an error for a bad address", async () => {
  const { toast } = await import("@/ui/toast");
  const ui = render(() => <OtherHostsInBrowser />);
  flush();
  const address = ui.getByLabelText("Host address") as HTMLInputElement;
  const label = ui.getByLabelText("Label") as HTMLInputElement;
  fireEvent.input(address, { target: { value: "https://b.tailnet.ts.net" } });
  fireEvent.input(label, { target: { value: "B" } });
  flush();
  fireEvent.submit(ui.container.querySelector("form")!);
  flush();
  expect(ui.getByText("B")).toBeTruthy();
  // bad address -> toast error, no new row
  fireEvent.input(address, { target: { value: "http://bad" } });
  fireEvent.submit(ui.container.querySelector("form")!);
  flush();
  expect(toast.error).toHaveBeenCalled();
});
