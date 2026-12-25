"use strict";
const { spawn } = require("node:child_process");
const fs = require("node:fs");
const { fail, install, program } = require("./install");

module.exports = async function run(name) {
  if (!fs.existsSync(program(name))) await install().catch(fail);
  const child = spawn(program(name), process.argv.slice(2), {
    stdio: "inherit",
    // Tells the program that npm owns its files, so its updater only names the npm command.
    env: { ...process.env, TYLLER_INSTALL: "npm" },
  });
  // A service manager stops this launcher; the program must stop with it.
  for (const signal of ["SIGINT", "SIGTERM", "SIGHUP"])
    process.on(signal, () => child.kill(signal));
  child.on("error", fail);
  child.on("exit", (code, signal) => {
    if (signal) process.kill(process.pid, signal);
    else process.exit(code ?? 1);
  });
};
