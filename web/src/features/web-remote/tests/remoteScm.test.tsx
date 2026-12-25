import { cleanup, render } from "@solidjs/testing-library";
import { flush } from "solid-js";
import { afterEach, expect, it, vi } from "vitest";

const open = vi.hoisted(() => vi.fn());
vi.mock("@/web/remoteApi", () => ({ scmOpenScoped: open }));
vi.mock("@/core/state", () => ({
  useStateStreamToken: () => () => "session",
  useTopic: (name: string) => ({ value: { branch: name } }),
}));

import {
  refreshRemoteScm,
  remoteScmState,
  remoteScmSummarySignal,
  useRemoteScm,
} from "../remoteScm";

afterEach(cleanup);

it("shows the branch of a repository that is made after the page opened", async () => {
  let answerLate: (value: null) => void = () => {};
  const late = new Promise<null>((resolve) => {
    answerLate = resolve;
  });
  open.mockReturnValueOnce(late).mockResolvedValue({
    repoId: "r1",
    summaryTopic: "git:r1",
    filesTopic: "git:r1:files",
  });
  render(() => {
    useRemoteScm(() => "sp-1");
    return null;
  });
  flush();
  expect(remoteScmSummarySignal()).toBeNull();
  refreshRemoteScm();
  flush();
  await vi.waitFor(() => {
    flush();
    expect(remoteScmSummarySignal()?.branch).toBe("git:r1");
  });
  // The answer to the first question comes last and is out of date.
  answerLate(null);
  await late;
  flush();
  expect(remoteScmState().state).toBe("open");
});
