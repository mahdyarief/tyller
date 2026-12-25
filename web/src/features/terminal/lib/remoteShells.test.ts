import { expect, it, vi } from "vitest";
import { remoteShellLoader } from "./shells";

it("discards late replies across hosts, caches a lease and invalidates on reconnect", async () => {
  let reply!: (paths: string[]) => void;
  const fetch = vi
    .fn()
    .mockReturnValueOnce(
      new Promise<string[]>((r) => {
        reply = r;
      }),
    )
    .mockResolvedValueOnce(["/bin/zsh"])
    .mockResolvedValueOnce([]);
  const load = remoteShellLoader(fetch);
  const old = load("a", 1);
  expect((await load("b", 1))[0].path).toBe("/bin/zsh");
  reply(["/bin/bash"]);
  expect(await old).toEqual([]);
  await load("b", 1);
  expect(fetch).toHaveBeenCalledTimes(2);
  expect(await load("b", 2)).toEqual([]);
});
