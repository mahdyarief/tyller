// Row 162: dedupe validated URLs; invalid filtered; copy/open only.
import { render } from "@solidjs/testing-library";
import { describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: vi.fn(async () => {}) }));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({ writeText: vi.fn(async () => {}) }));

import { DevServersPill } from "../DevServersPill";

describe("DevServersPill", () => {
  it("hides when no valid servers", () => {
    const { queryByLabelText } = render(() => <DevServersPill devServers={["not a url" as any]} />);
    expect(queryByLabelText(/server/i)).toBeNull();
  });
  it("shows the first port and how many more deduped servers there are", () => {
    const { getByLabelText } = render(() => (
      <DevServersPill devServers={["http://localhost:5173/", "http://localhost:5173/", "http://127.0.0.1:3000/"]} onOpenUrl={vi.fn()} />
    ));
    expect(getByLabelText("2 servers").textContent).toBe(":5173+1");
  });
});
