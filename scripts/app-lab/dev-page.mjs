// The page of a debug host. Every debug build loads its window from port 1420,
// whatever port a script uses, so only one run at a time may own that port.
//   node dev-page.mjs <folder of vite.config.ts> <port>
// Its Vite cache is not the one in node_modules: checkouts share that folder
// through a link, and a server of another checkout deletes the modules in it.
import { createHash } from "node:crypto";
import fs from "node:fs";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { pathToFileURL } from "node:url";

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

const listening = (port) => new Promise((resolve) => {
  const socket = net.connect(port, "127.0.0.1");
  socket.once("connect", () => { socket.destroy(); resolve(true); });
  socket.once("error", () => resolve(false));
});

/** Waits for port 1420 and keeps it for this process. The lock is a name in the
 * network namespace: it goes with the process, and `bwrap --unshare-net` has its own. */
export async function holdPort1420({ note = console.log, ms = 45 * 60_000 } = {}) {
  const end = Date.now() + ms;
  let told = false;
  for (;;) {
    const lock = net.createServer();
    const got = await new Promise((resolve) => {
      lock.once("error", () => resolve(false));
      lock.listen("\0tyller-debug-page-1420", () => resolve(true));
    });
    lock.unref();
    // A run without this lock may still have the port.
    if (got && !(await listening(1420))) return;
    if (got) await new Promise((resolve) => lock.close(resolve));
    if (Date.now() > end) throw new Error("port 1420 on 127.0.0.1 stayed busy (another run owns it)");
    if (!told) note("waiting for port 1420, another run owns it");
    told = true;
    await sleep(1000);
  }
}

/** Used by one server at a time: guarded by the lock, or named by the caller. */
export function cacheDir(root) {
  const id = createHash("sha256").update(path.resolve(root)).digest("hex").slice(0, 12);
  return process.env.TYLLER_VITE_CACHE || path.join(process.env.REACH_TMP || path.join(os.homedir(), "tmp"), `tyller-vite-${id}`);
}

/** What the page may read. node_modules can be a link into another checkout, whose
 * packages (the terminal's WASM) Vite would then refuse with 403. */
export function readable(root) {
  const checkout = path.dirname(path.resolve(root));
  const installed = fs.realpathSync(path.join(checkout, "node_modules"));
  // Where the packages themselves are, when node_modules only links to another checkout's.
  const store = fs.realpathSync(path.join(checkout, "node_modules", ".pnpm"));
  return { allow: [checkout, installed, store, path.join(path.dirname(installed), "packages")] };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { createServer } = await import("vite");
  const [root, port] = process.argv.slice(2);
  const server = await createServer({
    configFile: path.join(root, "vite.config.ts"),
    cacheDir: cacheDir(root),
    // Files that change during a run must not reload the page.
    server: { host: "127.0.0.1", port: Number(port), strictPort: true, open: false, hmr: false, watch: null, fs: readable(root) },
  });
  await server.listen();
  console.log("ready");
}
