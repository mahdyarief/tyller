import { render, fireEvent } from "@solidjs/testing-library";
import { describe, expect, it, vi } from "vitest";
import { DiagnosticsBadge } from "../DiagnosticsBadge";

describe("DiagnosticsBadge", () => {
  it("opens problems panel when clicked", () => {
    const onOpen = vi.fn();
    const { getByLabelText, getByText } = render(() => (
      <DiagnosticsBadge counts={{ errors: 2, warnings: 1 }} onOpen={onOpen} />
    ));
    fireEvent.click(getByLabelText("Open problems panel"));
    expect(onOpen).toHaveBeenCalled();
    expect(getByText("2")).toBeTruthy();
    expect(getByText("1")).toBeTruthy();
  });

  it("renders nothing when there are no issues", () => {
    const { queryByLabelText } = render(() => <DiagnosticsBadge counts={{ errors: 0, warnings: 0 }} />);
    expect(queryByLabelText("Open problems panel")).toBeNull();
  });
});
