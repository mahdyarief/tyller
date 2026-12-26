"""App lab: ground-truth resource benchmark of the REAL Tyller application (macOS).

Unlike scripts/renderer-profile (a synthetic renderer in a bare WKWebView) this builds the real
app, with the full application shell, real PTYs, real tabs/splits and the real window, from a source
tree compiled with the `bench` cargo feature and `TYLLER_BENCH=1`. A scenario driver compiled into
that build (web/src/features/bench) runs inside the UI using the app's own tab actions and reports phase events
to this orchestrator over a local HTTP server (the scripts/pty-smoke pattern). For every event the
orchestrator samples exactly the app's own processes (host, WebContent, GPU, Networking: the pids
come from the webview itself, see src-tauri/src/modules/bench.rs), with per-category `footprint`,
`vmmap`, rusage V6 CPU/energy/wakeups, and the in-app diagnostics the driver attached.

Scenarios (`--scenario`):
  tabs           shell tab + agent tab (`--variant 4`: shell, agent, split agent+agent, shell);
                 switch tabs `--cycles` times with `--dwell-ms` dwell, sample after each switch
  resize         window drag-resize cycles with live-resize semantics (shrink/grow in steps)
  split-drag     pane divider dragged back and forth with real mouse events (shell|agent split)
  occlusion      order the window out/front `--cycles` times
  agents-steady  1 visible + `--hidden-agents` hidden agent tabs for `--duration` s (CPU/energy)
  idle           one idle shell for `--duration` s
  input          native key events / input-method calls into a PTY reader (pass/fail in page.log)

The app runs from an isolated bundle (identifier io.github.mahdyarief.tyller.app-lab, its own HOME), never
the user's profile; the bench build refuses to start under the product identifier. Build once
(`--build-only`, release with the feature, a separate cargo target dir) and reuse with
`--reuse-build`. To measure a pristine revision rather than the working tree use
`scripts/app-lab/export-tree.sh DEST [REV]` and pass `--source DEST`. The revision must include the
React-era or Solid app-lab instrumentation, and its matching frontend dependencies must be available.

Every run writes one JSON report (raw samples, a 1 Hz counter timeline, derived metrics and a
human summary); `--compare A.json [B.json ...]` prints deltas (medians when repeated).
"""

import fcntl
import hashlib
import json
import os
import platform
import queue
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from pathlib import Path

sys.dont_write_bytecode = True
HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
sys.path.insert(0, str(HERE))
sys.path.insert(0, str(REPO / "scripts/renderer-profile"))
import app_report  # noqa: E402
import procstats  # noqa: E402
from bench_common import footprint_of, session_locked  # noqa: E402
from run_setup import (  # noqa: E402
    LOCK_PATH,
    MAX_ATTEMPTS,
    SCOPE,
    ReportServer,
    build,
    clean_profile,
    descendants,
    host_timeout,
    other_benchmarks,
    parse_args,
    scenario_json,
    sh,
)

procstats.ROLE_BY_NAME["tyller"] = "host"
procstats.ROLE_ORDER[:] = ["host", "web_content", "web_content_prewarmed", "gpu", "networking", "workload"]
procstats.ROLE_LABEL["workload"] = "PTY-procs"

def _terminate(signum, frame):  # run the cleanup in `run` (kill the app, remove the profile)
    raise KeyboardInterrupt(f"signal {signum}")


def main() -> int:
    args = parse_args(__doc__)
    signal.signal(signal.SIGTERM, _terminate)
    if args.recompute:
        for path in args.recompute:
            stored = app_report.load(path)
            stored["metrics"] = app_report.round_metrics(app_report.compute_metrics(stored))
            stored["humanSummary"] = app_report.summarize(stored)
            Path(path).write_text(app_report.dump(stored))
            print(f"Recomputed {path}")
        return 0
    if args.compare and args.candidate:
        print(app_report.compare([app_report.load(p) for p in args.compare], [app_report.load(p) for p in args.candidate]))
        return 0
    if platform.system() != "Darwin":
        raise SystemExit("The app lab requires macOS (footprint, vmmap, WKWebView).")
    if not args.scenario and not args.build_only:
        raise SystemExit("--scenario is required")
    source = (args.source or REPO).resolve()
    output = (args.output or Path(tempfile.mkdtemp(prefix="tyller-app-lab-"))).resolve()
    output.mkdir(parents=True, exist_ok=True)
    target_dir = (args.target_dir or output.parent / f"app-lab-target-{args.profile}").resolve()
    app = args.app.resolve() if args.app else build(args, source, output, target_dir)
    if args.build_only:
        print(f"Built {app}")
        return 0
    # Only one benchmark window at a time (building is fine alongside a run).
    lock = LOCK_PATH.open("w")
    try:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except OSError:
        raise SystemExit(f"Another app-lab run holds {LOCK_PATH}")

    if session_locked():
        deadline = time.monotonic() + args.wait_unlocked
        while session_locked() and time.monotonic() < deadline:
            time.sleep(10)
        if session_locked():
            raise SystemExit("The login session is locked, so the benchmark window cannot be visible. Unlock the screen and rerun (or pass --wait-unlocked SECONDS).")
    deadline = time.monotonic() + args.wait_exclusive
    while other_benchmarks():
        if time.monotonic() > deadline:
            raise SystemExit(f"Another benchmark window is running: {other_benchmarks()}")
        print(f"waiting for {other_benchmarks()} to finish...", flush=True)
        time.sleep(20)

    return run(args, app, source, output)

def run(args, app: Path, source: Path, output: Path) -> int:
    home = output / "home"
    clean_profile(home)
    report_path = (args.report or output / "report.json").resolve()
    report_path.parent.mkdir(parents=True, exist_ok=True)
    scenario = scenario_json(args)
    timeout = host_timeout(args, scenario)
    vmmap_enabled = args.vmmap if args.vmmap is not None else args.scenario in ("tabs", "resize", "split-drag", "occlusion")
    import plistlib

    executable = app / "Contents/MacOS" / plistlib.loads((app / "Contents/Info.plist").read_bytes())["CFBundleExecutable"]

    revision = subprocess.run(["git", "-C", str(source), "rev-parse", "HEAD"], text=True, capture_output=True)
    has_git = revision.returncode == 0 and (source / ".git").exists()
    build_seconds = {}
    if (output / "build-seconds.json").exists():
        build_seconds = json.loads((output / "build-seconds.json").read_text())
    manifest = {
        "schema": "tyller-app-lab/1",
        "scope": SCOPE,
        "config": {
            "scenario": args.scenario, "label": args.label, "profile": args.profile, "vmmap": vmmap_enabled,
            "categories": args.categories, "pollIntervalS": args.poll_interval, "hostTimeoutS": timeout,
            "scenarioJson": {k: v for k, v in scenario.items() if k != "agentCommand"},
            "agentArgs": args.agent_args, "buildSeconds": build_seconds,
        },
        "sourceRevision": revision.stdout.strip() if has_git else args.revision,
        "sourceTree": str(source),
        "platform": platform.platform(),
        "environment": {
            "chip": sh("sysctl", "-n", "machdep.cpu.brand_string"), "logicalCpus": sh("sysctl", "-n", "hw.ncpu"),
            "memoryBytes": sh("sysctl", "-n", "hw.memsize"), "macOS": sh("sw_vers", "-productVersion"), "build": sh("sw_vers", "-buildVersion"),
            "power": (sh("pmset", "-g", "batt").splitlines() or [""])[0], "thermal": sh("pmset", "-g", "therm"),
            "displays": sh("system_profiler", "SPDisplaysDataType").count("Resolution:"),
            "loadAverageStart": [round(v, 2) for v in os.getloadavg()],
        },
        "appBinarySha256": hashlib.sha256(executable.read_bytes()).hexdigest(),
        "qualification": {"qualified": True, "failures": []},
        "warnings": [],
        "samples": [],
        "series": [],
    }

    server = ReportServer()
    window_server = procstats.find_pid("WindowServer")
    poller = procstats.Poller(args.poll_interval, window_server)
    started = time.monotonic()
    warnings: set[str] = set()
    env = {
        **{k: v for k, v in os.environ.items() if not k.startswith(("TAURI_", "VITE_", "CARGO_"))},
        "HOME": str(home), "TYLLER_BENCH_ISOLATED": "1",
        "TYLLER_BENCH_SCENARIO": json.dumps(scenario), "TYLLER_BENCH_REPORT_URL": server.url,
        "SHELL": os.environ.get("SHELL", "/bin/zsh"),
    }
    env.pop("ZDOTDIR", None)
    log = (output / "app.log").open("w")
    churn = None
    if args.scenario == "fs-churn":
        if not args.cwd_shell:
            args.cwd_shell = output / "workspace"
            subprocess.run([shutil.which("node"), str(HERE / "fs-churn.mjs"), "prepare", str(args.cwd_shell), str(REPO)], check=True)
        scenario["cwds"] = {"shell": str(args.cwd_shell.resolve())}
        if not (args.cwd_shell / "web/src/features/explorer").is_dir():
            scenario["fsSourceDirs"] = ["src", "src/modules", "src/modules/explorer"]
        env["TYLLER_BENCH_SCENARIO"] = json.dumps(scenario)
    launch_args = [str(args.cwd_shell.resolve())] if args.cwd_shell else []
    process = subprocess.Popen([str(executable), *launch_args], cwd=home, env=env, stdout=log, stderr=subprocess.STDOUT, start_new_session=True)
    manifest["hostPid"] = process.pid
    # Hold the display awake (like the lab host's process assertion) so the idle timer cannot lock
    # the screen and occlude the window mid-run; -w ends it with the app.
    awake = subprocess.Popen(["caffeinate", "-d", "-i", "-u", "-w", str(process.pid)])
    poller.start()
    failed: BaseException | None = None
    consecutive_failures = 0
    final_phase = None

    light_phases = re.compile(args.light_phases)

    def after_sample(phase: str) -> None:
        """Scenario side effects that must start right after a phase was sampled."""
        nonlocal churn
        if args.scenario != "fs-churn":
            return
        if phase == "measure-start" and churn is None and not args.no_churn:
            churn = subprocess.Popen([shutil.which("node"), str(HERE / "fs-churn.mjs"), "run", str(args.cwd_shell.resolve()), *args.churn_args.split()], stdout=(output / "churn.log").open("w"), stderr=subprocess.STDOUT, start_new_session=True)
        if phase == "measure-start" and args.unfocused:
            subprocess.run(["open", "-a", "Finder"], check=False)
        if phase == "measure-end" and churn is not None:
            stop_churn()

    def stop_churn() -> None:
        nonlocal churn
        if churn is not None and churn.poll() is None:
            try:
                os.killpg(churn.pid, signal.SIGTERM)
            except ProcessLookupError:
                pass
            churn.wait(timeout=10)
        churn = None

    def take_sample(event: dict) -> dict:
        native = event.get("native") or {}
        members, member_warnings = procstats.resolve_members(native)
        if "host" not in members.values():
            raise RuntimeError(f"Cannot identify the app's host process: {member_warnings}")
        warnings.update(member_warnings)
        table = procstats.process_table()
        kids = [pid for pid in descendants(process.pid, table) if pid not in members]
        ids = list(members)
        t_pre = time.monotonic_ns()
        wall = time.time()
        pre = {str(pid): app_report.compact_rusage(procstats.rusage(pid)) for pid in ids + kids}
        ws_pre = procstats.ps_cpu_ns(window_server) if window_server else None
        cycle = event.get("cycle") or 0
        light = args.sampling == "light" and bool(light_phases.match(event["phase"])) and not (args.full_every and cycle % args.full_every == 0)
        if light:
            # Counters only: no tool touches the target, so the timeline shows its own behaviour.
            roles = {str(pid): role for pid, role in members.items()}
            roles.update({str(pid): "workload" for pid in kids})
            by_role = {members[pid]: (pre[str(pid)] or {}).get("phys_footprint", 0) for pid in ids}
            poller.set_members(members)
            return {
                "phase": event["phase"], "light": True, "tMonoNs": t_pre, "tMonoNsPost": t_pre, "tWall": wall,
                "elapsedS": time.monotonic() - started, "event": app_report.slim_event(event),
                "members": ids, "roles": roles, "rusage": pre, "rusagePost": pre,
                "windowServerCpuNs": ws_pre, "windowServerCpuNsPost": ws_pre,
                "footprintByRole": by_role, "footprintTotal": sum(by_role.values()),
                "loadAverage": [round(v, 2) for v in os.getloadavg()],
            }
        raw = footprint_of(ids, output / "sample-footprint.json", args.categories)
        vmmap = {}
        if vmmap_enabled:
            vmmap = {role: app_report.compact_vmmap(procstats.vmmap_summary(pid)) for pid, role in members.items() if role in ("web_content", "gpu")}
        surfaces = {}
        if args.iosurfaces:
            surfaces = {role: app_report.vmmap_iosurfaces(pid) for pid, role in members.items() if role in ("web_content", "gpu", "host")}
        t_post = time.monotonic_ns()
        post = {str(pid): app_report.compact_rusage(procstats.rusage(pid)) for pid in ids + kids}
        ws_post = procstats.ps_cpu_ns(window_server) if window_server else None
        compact = app_report.compact_footprint(raw, members)
        roles = {str(pid): role for pid, role in members.items()}
        roles.update({str(pid): "workload" for pid in kids})
        poller.set_members(members)
        return {
            "phase": event["phase"], "tMonoNs": t_pre, "tMonoNsPost": t_post, "tWall": wall,
            "elapsedS": time.monotonic() - started, "event": app_report.slim_event(event),
            "members": ids, "roles": roles, "rusage": pre, "rusagePost": post,
            "windowServerCpuNs": ws_pre, "windowServerCpuNsPost": ws_post,
            "footprint": compact, "footprintByRole": compact["byRole"], "footprintTotal": compact["total"],
            **({"vmmap": vmmap} if vmmap else {}),
            **({"iosurfaces": surfaces} if surfaces else {}),
            "loadAverage": [round(v, 2) for v in os.getloadavg()],
        }

    try:
        deadline = time.monotonic() + timeout
        first_event_by = time.monotonic() + 120
        while True:
            try:
                event, done, reply = server.events.get(timeout=1)
            except queue.Empty:
                if process.poll() is not None:
                    raise RuntimeError(f"The app exited ({process.returncode}) before finishing; see {output / 'app.log'}")
                if time.monotonic() > deadline:
                    raise RuntimeError(f"Timed out after {timeout:.0f}s")
                if not manifest["samples"] and time.monotonic() > first_event_by:
                    raise RuntimeError(f"The scenario driver never reported (page log: {server.log[-3:]}); see {output / 'app.log'}")
                continue
            phase = event.get("phase")
            try:
                if phase == "error":
                    raise RuntimeError(event)
                if phase == "done":
                    manifest["samples"].append({"phase": "done", "tMonoNs": time.monotonic_ns(), "event": app_report.slim_event(event)})
                    final_phase = "done"
                    break
                reasons = app_report.qualify(args.scenario, phase, event)
                if reasons and event.get("attempt", 1) < MAX_ATTEMPTS and phase not in ("setup", "blank"):
                    # Focus was taken by something else just before the event: have the page bring
                    # the window back and report the same phase again instead of keeping bad evidence.
                    reply["retry"] = True
                    manifest["qualification"].setdefault("retried", []).append({"phase": phase, "reasons": reasons})
                    print(json.dumps({"phase": phase, "retry": reasons}), flush=True)
                    continue
                sample = take_sample(event)
                if reasons:
                    manifest["qualification"]["qualified"] = False
                    manifest["qualification"]["failures"].append({"phase": phase, "reasons": reasons})
                    consecutive_failures += 1
                    if consecutive_failures >= args.max_consecutive_failures:
                        locked = " (the login session is locked)" if session_locked() else ""
                        raise RuntimeError(f"Aborting after {consecutive_failures} consecutive unqualified samples{locked}: {reasons}")
                else:
                    consecutive_failures = 0
                manifest["samples"].append(sample)
                after_sample(phase)
                print(json.dumps({"phase": phase, "footprintMiB": round(sample["footprintTotal"] / 1048576, 1), **({"unqualified": reasons} if reasons else {})}), flush=True)
            finally:
                done.set()
    except BaseException as error:  # a partial report is still worth keeping
        failed = error
        manifest["incomplete"] = True
        manifest["error"] = repr(error)
    finally:
        stop_churn()
        poller.stop()
        for kill in (signal.SIGTERM, signal.SIGKILL):
            if process.poll() is not None:
                break
            try:
                os.killpg(process.pid, kill)
            except ProcessLookupError:
                break
            try:
                process.wait(timeout=10)
            except subprocess.TimeoutExpired:
                pass
        awake.terminate()
        server.httpd.shutdown()
        log.close()
        if server.log:
            (output / "page.log").write_text("\n".join(server.log))
        manifest["series"] = poller.series
        manifest["environment"]["loadAverageEnd"] = [round(v, 2) for v in os.getloadavg()]
        manifest["warnings"] = sorted(warnings)
        samples = [s for s in manifest["samples"] if "footprint" in s]
        cpus = int(manifest["environment"].get("logicalCpus") or 0)
        busiest = max((s["loadAverage"][0] for s in samples), default=0)
        if cpus and busiest > cpus / 2:
            manifest["qualification"].setdefault("advisories", []).append(
                f"system load average reached {busiest:.1f} on {cpus} logical CPUs; CPU, energy and timing figures may be inflated by other work"
            )
        if samples:
            try:
                manifest["metrics"] = app_report.round_metrics(app_report.compute_metrics({**manifest, "samples": samples}))
                manifest["humanSummary"] = app_report.summarize({**manifest, "samples": samples})
            except Exception as error:
                manifest["metricsError"] = repr(error)
        report_path.write_text(app_report.dump(manifest))
        clean_profile(home)
        shutil.rmtree(home, ignore_errors=True)
    if "humanSummary" in manifest:
        print("\n" + manifest["humanSummary"])
    if args.compare:
        print("\n" + app_report.compare([app_report.load(p) for p in args.compare], app_report.load(report_path)))
    print(f"\nSaved {report_path}")
    if failed is not None:
        raise failed
    if not manifest["qualification"]["qualified"]:
        print("Run failed qualification: keep the app window visible/focused and rerun.", file=sys.stderr)
        return 2
    return 0

if __name__ == "__main__":
    raise SystemExit(main())
