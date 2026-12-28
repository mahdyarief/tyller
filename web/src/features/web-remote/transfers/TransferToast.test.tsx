// @vitest-environment jsdom

import { TransferToast } from "@/features/web-remote/transfers/TransferToast";
import { fireEvent, render, screen } from "@solidjs/testing-library";
import { describe, expect, it, vi } from "vitest";

describe("TransferToast", () => {
  it("calls onCancel when Cancel is clicked while running", () => {
    const onCancel = vi.fn();
    const onDismiss = vi.fn();
    render(() => (
      <TransferToast
        name="file.zip"
        done={10}
        total={100}
        startedAt={0}
        now={1000}
        status="uploading"
        onCancel={onCancel}
        onDismiss={onDismiss}
      />
    ));
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(onCancel).toHaveBeenCalledTimes(1);
    expect(onDismiss).not.toHaveBeenCalled();
  });

  it("calls onDismiss via Close when finished", () => {
    const onCancel = vi.fn();
    const onDismiss = vi.fn();
    render(() => (
      <TransferToast
        name="file.zip"
        done={100}
        total={100}
        startedAt={0}
        now={1000}
        status="done"
        onCancel={onCancel}
        onDismiss={onDismiss}
      />
    ));
    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    expect(onDismiss).toHaveBeenCalledTimes(1);
  });
});
