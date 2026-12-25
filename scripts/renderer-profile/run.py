"""Opt-in, isolated macOS WKWebView renderer lab. Never opens the user's Tyller profile.

Builds the real Tyller WebGPU renderer and the real Ghostty WASM models into a native WKWebView
host, drives a synthetic workload through the model write API (no PTY), and samples physical
footprint, CPU time and energy of the host plus its WebKit helpers.

Workloads (`--workload`):
  default    the original tab-switch / resize / repaint workload (footprint only)
  occlusion  repeated window occlusion (order out, cover window or miniaturize) with a longer
             hold than the 2 s reclaim delay; optional forced-GC probes
  canvas     the same occlusion cycles on a raw WebGPU canvas (no Tyller renderer) to compare
             canvas teardown strategies with --variant
  move       small-step and jump window moves while terminals trickle output
  tabs       alternate between a one-pane and a four-pane tab, dwelling longer than the old
             two second idle-canvas deadline on each (tab-switch footprint trend)
  agents     Ink-like redraw + token streaming into K visible panes and H hidden models
  idle       the same panes with no output

Every run writes one JSON report (raw samples, a 1 Hz counter timeline and derived metrics)
and prints a human summary. `--compare baseline.json` prints deltas against an earlier report.
"""

import hashlib
import http.server
import json
import os
import platform
import plistlib
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path
from urllib.parse import urlencode

sys.dont_write_bytecode = True  # keep the repository free of __pycache__ from the sibling modules
sys.path.insert(0, str(Path(__file__).resolve().parent))
import lab_report  # noqa: E402
import procstats  # noqa: E402
from run_args import (  # noqa: E402
    LEGACY_PHASES,
    SCOPE,
    environment,
    parse_args,
    qualify,
    session_locked,
)

args = parse_args(__doc__)

if args.recompute:
    for path in args.recompute:
        stored = lab_report.load(path)
        stored["metrics"] = {name: round(value, 4) if isinstance(value, float) else value for name, value in lab_report.compute_metrics(stored).items()}
        stored["humanSummary"] = lab_report.summarize(stored)
        stored.pop("metricsError", None)
        Path(path).write_text(lab_report.dump(stored))
        print(f"Recomputed {path}")
    raise SystemExit(0)
if args.compare and args.candidate:
    print(lab_report.compare([lab_report.load(p) for p in args.compare], [lab_report.load(p) for p in args.candidate]))
    raise SystemExit(0)
if platform.system() != "Darwin":
    raise SystemExit("This profile requires macOS, Xcode command line tools, and footprint.")
hidden_ms = args.hidden_ms if args.hidden_ms is not None else (1200 if args.control_no_reclaim else 3000)
expect_reclaim = not args.control_no_reclaim
if args.occlusion_mode == "none" and args.workload != "canvas":
    raise SystemExit("--occlusion-mode none is only meaningful for the canvas workload")
if args.workload == "occlusion" and expect_reclaim and hidden_ms <= 2000:
    raise SystemExit("--hidden-ms must exceed the 2000 ms presentation reclaim delay (or use --control-no-reclaim)")
if args.workload == "occlusion" and not expect_reclaim and hidden_ms >= 1900:
    raise SystemExit("--control-no-reclaim requires --hidden-ms below the 2000 ms reclaim delay")

root = Path(__file__).resolve().parent
repo = root.parent.parent
output = (args.output or Path(tempfile.mkdtemp(prefix="tyller-renderer-profile-"))).resolve()
output.mkdir(parents=True, exist_ok=True)
source = (args.source or repo).resolve()
dist = output / "dist"
bundle = output / "Tyller Renderer Lab.app"
executable = bundle / "Contents/MacOS/renderer-lab"
executable.parent.mkdir(parents=True, exist_ok=True)
vmmap_enabled = args.vmmap if args.vmmap is not None else args.workload in ("occlusion", "canvas", "move", "resize", "tabs")
cycling = args.workload in ("occlusion", "canvas", "tabs")
report_path = (args.report or output / "report.json").resolve()
report_path.parent.mkdir(parents=True, exist_ok=True)

duration = args.duration if args.duration is not None else (30 if args.workload == "idle" else 60)
if args.timeout is not None:
    host_timeout = args.timeout
elif args.workload == "default":
    host_timeout = 600 if args.inspect else 120
elif args.workload == "tabs":
    host_timeout = args.cycles * (2 * args.dwell_ms + 4000) / 1000 + 240
elif cycling:
    host_timeout = args.cycles * (hidden_ms + args.visible_ms + 4000) / 1000 + 240 + (240 if args.force_gc != "none" else 0)
elif args.workload in ("move", "resize"):
    host_timeout = 420
else:
    host_timeout = duration + args.warmup + 120

if session_locked():
    deadline = time.monotonic() + args.wait_unlocked
    if args.wait_unlocked:
        print("The login session is locked; waiting for it to be unlocked...", flush=True)
    while session_locked() and time.monotonic() < deadline:
        time.sleep(10)
    if session_locked():
        raise SystemExit("The login session is locked, so the benchmark window cannot be visible. Unlock the screen and rerun (or pass --wait-unlocked SECONDS).")

# ---------------------------------------------------------------------------------------------
# Build
# ---------------------------------------------------------------------------------------------

env = {**os.environ, "TYLLER_PROFILE_SOURCE_ROOT": str(source), "TYLLER_RENDERER_DIST": str(dist)}
if args.reuse_build and (dist / "index.html").exists() and executable.exists():
    print(f"Reusing the build in {output} (artifact hashes are recorded in the report)", flush=True)
else:
    with (output / "build.log").open("w") as log:
        subprocess.run(["pnpm", "exec", "vite", "build", "--config", str(root / "vite.config.ts")], cwd=repo, env=env, stdout=log, stderr=log, check=True)
        subprocess.run(["swiftc", "-module-cache-path", str(output / "swift-cache"), str(root / "Lab.swift"), "-o", str(executable)], stdout=log, stderr=log, check=True)


class Handler(http.server.SimpleHTTPRequestHandler):
    def __init__(self, *a, **kw):
        super().__init__(*a, directory=str(dist), **kw)

    def log_message(self, *a):
        pass


server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
threading.Thread(target=server.serve_forever, daemon=True).start()

revision = subprocess.run(["git", "-C", str(source), "rev-parse", "HEAD"], text=True, capture_output=True)
diff = subprocess.run(["git", "-C", str(source), "diff", "HEAD"], capture_output=True)
if (revision.returncode or not (source / ".git").exists()) and not args.revision:
    raise SystemExit("Source archives require --revision to identify the baseline")
has_git = revision.returncode == 0 and (source / ".git").exists()

config = {
    "workload": args.workload,
    "label": args.label,
    "panes": args.panes,
    "occlusionMode": args.occlusion_mode if args.workload in ("occlusion", "canvas") else None,
    "variant": args.variant if args.workload == "canvas" else None,
    "cycles": args.cycles if cycling else None,
    "hiddenMs": hidden_ms if args.workload in ("occlusion", "canvas") else None,
    "dwellMs": args.dwell_ms if args.workload == "tabs" else None,
    "order": args.order if args.workload == "tabs" else None,
    "parkMs": args.park_ms,
    "controlNoReclaim": args.control_no_reclaim if args.workload == "occlusion" else None,
    "visibleMs": args.visible_ms if args.workload in ("occlusion", "canvas") else None,
    "forceGc": args.force_gc if cycling else None,
    "gcWhen": args.gc_when if cycling and args.force_gc != "none" else None,
    "steps": args.steps if args.workload == "move" else None,
    "jumps": args.jumps if args.workload == "move" else None,
    "stepPoints": args.step_points if args.workload == "move" else None,
    "hidden": args.hidden if args.workload in ("agents", "idle") else None,
    "duration": duration if args.workload in ("agents", "idle") else None,
    "warmup": args.warmup if args.workload in ("agents", "idle") else None,
    "tick": args.tick if args.workload in ("agents", "idle") else None,
    "blink": args.blink,
    "categories": args.categories,
    "vmmap": vmmap_enabled,
    "instrument": args.instrument,
    "pollIntervalS": args.poll_interval,
    "hostTimeoutS": host_timeout,
}
manifest = {
    "schema": "tyller-renderer-lab/2",
    "scope": SCOPE,
    "config": config,
    "sourceRevision": revision.stdout.strip() if has_git else args.revision,
    "revisionEvidence": "Git checkout" if has_git else "Caller-labelled source archive",
    "sourceDiffSha256": hashlib.sha256(diff.stdout).hexdigest() if has_git and diff.returncode == 0 else None,
    "platform": platform.platform(),
    "inspectionEnabled": args.inspect,
    "panesPerTab": args.panes,
    "environment": environment(),
    "artifacts": {str(p.relative_to(dist)): hashlib.sha256(p.read_bytes()).hexdigest() for p in sorted(dist.rglob("*")) if p.is_file()},
    "qualification": {"qualified": True, "failures": []},
    "warnings": [],
    "samples": [],
    "series": [],
    "nativeEvents": [],
}

query: dict[str, object] = {"panes": args.panes}
if args.park_ms is not None:
    query["parkMs"] = args.park_ms
if args.instrument is not None:
    query["instrument"] = args.instrument
if args.workload != "default":
    query.update({
        "workload": args.workload, "blink": args.blink,
        "mode": args.occlusion_mode, "variant": args.variant, "resizeSteps": args.resize_steps, "dwellMs": args.dwell_ms, "order": args.order, "cycles": args.cycles, "hiddenMs": hidden_ms, "visibleMs": args.visible_ms,
        "gc": args.force_gc, "gcWhen": args.gc_when, "sampleHidden": 0 if args.control_no_reclaim else 1,
        "steps": args.steps, "jumps": args.jumps, "stepPoints": args.step_points, "resizeMode": args.resize_mode, "idleAfter": 1 if args.idle_after else 0, "nativeSignal": 1 if args.native_signal else 0, "noGpu": 1 if args.no_gpu else 0, "scrollbackLines": args.scrollback_lines,
        "hidden": args.hidden, "duration": duration, "warmup": args.warmup, "tick": args.tick,
    })
url = f"http://127.0.0.1:{server.server_port}/?{urlencode(query)}" + ("&inspect=1" if args.inspect else "")
with (bundle / "Contents/Info.plist").open("wb") as info:
    plistlib.dump({"CFBundleIdentifier": "io.github.mahdyarief.tyller.renderer-lab", "CFBundleExecutable": "renderer-lab", "CFBundleName": "Tyller Renderer Lab", "CFBundlePackageType": "APPL", "NSHighResolutionCapable": True, "TyllerLabURL": url}, info)

# ---------------------------------------------------------------------------------------------
# Sampling
# ---------------------------------------------------------------------------------------------

window_server = procstats.find_pid("WindowServer")
poller = procstats.Poller(args.poll_interval, window_server)
started = time.monotonic()
manifest_warnings: set[str] = set()


def footprint_of(ids: list[int], path: Path) -> dict:
    command = ["footprint", "--swapped", "-j", str(path)]
    if not args.categories:
        command.insert(1, "--noCategories")
    for pid in ids:
        command += ["-p", str(pid)]
    subprocess.run(command, stdout=subprocess.DEVNULL, check=True)
    footprint = json.loads(path.read_text())
    path.unlink(missing_ok=True)
    if footprint.get("errors"):
        raise RuntimeError(footprint["errors"])
    return footprint


def take_sample(event: dict) -> dict:
    """Counters first (closest to the event), then the slower footprint call, then counters again."""
    phase = event["phase"]
    members, warnings = procstats.resolve_members(event.get("native") or {})
    if "host" not in members.values():
        raise RuntimeError(f"Cannot identify the benchmark host process: {warnings}")
    manifest_warnings.update(warnings)
    ids = list(members)
    t_pre = time.monotonic_ns()
    wall = time.time()
    pre = {str(pid): procstats.rusage(pid) for pid in ids}
    ws_pre = procstats.ps_cpu_ns(window_server) if window_server else None
    footprint = footprint_of(ids, output / "sample-footprint.json")
    vmmap = {}
    if vmmap_enabled:
        vmmap = {role: procstats.vmmap_summary(pid) for pid, role in members.items() if role in ("web_content", "gpu")}
    t_post = time.monotonic_ns()
    post = {str(pid): procstats.rusage(pid) for pid in ids}
    ws_post = procstats.ps_cpu_ns(window_server) if window_server else None
    by_role: dict[str, int] = {}
    for process in footprint["processes"]:
        role = members.get(process["pid"], process["name"])
        by_role[role] = by_role.get(role, 0) + process["footprint"]
    poller.set_members(members)
    return {
        "phase": phase,
        "tMonoNs": t_pre,
        "tMonoNsPost": t_post,
        "tWall": wall,
        "elapsedS": time.monotonic() - started,
        "event": event,
        "members": ids,
        "roles": {str(pid): role for pid, role in members.items()},
        "rusage": pre,
        "rusagePost": post,
        "windowServerCpuNs": ws_pre,
        "windowServerCpuNsPost": ws_post,
        "footprint": footprint,
        **({"vmmap": vmmap} if vmmap else {}),
        "footprintByRole": by_role,
        "footprintTotal": footprint["total footprint"],
        "loadAverage": [round(v, 2) for v in os.getloadavg()],
    }

# ---------------------------------------------------------------------------------------------
# Run
# ---------------------------------------------------------------------------------------------

command = [str(executable), url]
if args.inspect:
    command.append(str(output))
process = subprocess.Popen(
    command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
    env={**os.environ, "TYLLER_LAB_CONTROL": "1", "TYLLER_LAB_TIMEOUT": str(host_timeout)},
)
manifest["hostPid"] = process.pid
poller.start()
failed = None
consecutive_failures = 0
try:
    with (output / "events.jsonl").open("w") as log:
        for line in process.stdout:
            log.write(line)
            log.flush()
            arrival = time.monotonic_ns()
            try:
                event = json.loads(line)
            except ValueError:
                continue
            if "native" in event and isinstance(event["native"], str):
                event["tMonoNs"] = arrival
                manifest["nativeEvents"].append(event)
                continue
            phase = event.get("phase")
            if not phase:
                continue
            if phase == "error":
                raise RuntimeError(event)
            if args.workload == "default":
                # Legacy behaviour: strict phase list.
                if phase not in LEGACY_PHASES:
                    raise RuntimeError(f"Unknown benchmark phase: {phase}")
            elif phase == "done":
                manifest["samples"].append({"phase": "done", "tMonoNs": arrival, "event": event})
                continue
            sample = take_sample(event)
            reasons = qualify(phase, event, args, expect_reclaim) if args.workload != "default" else []
            if args.workload == "default" and phase in {"streamed", "switched", "resized", "repainted"} and (
                not event["gpu"]["windowFocused"] or any(s["visible"] and s["documentSuspended"] for s in event["surfaces"])
            ):
                raise RuntimeError("Keep the renderer fixture visible and focused during measurement")
            if reasons:
                manifest["qualification"]["qualified"] = False
                manifest["qualification"]["failures"].append({"phase": phase, "reasons": reasons})
                consecutive_failures += 1
                if args.workload != "default" and consecutive_failures >= args.max_consecutive_failures:
                    locked = " (the login session is locked)" if session_locked() else ""
                    raise RuntimeError(f"Aborting after {consecutive_failures} consecutive unqualified samples{locked}: {reasons}")
            else:
                consecutive_failures = 0
            manifest["samples"].append(sample)
            print(json.dumps({"phase": phase, "footprintMiB": round(sample["footprintTotal"] / 1048576, 2), **({"unqualified": reasons} if reasons else {})}), flush=True)
            if event.get("sync"):
                try:
                    process.stdin.write(f"ack {event['sync']}\n")
                    process.stdin.flush()
                except BrokenPipeError:
                    raise RuntimeError("Benchmark host exited while a sample was pending")
    last_phase = manifest["samples"][-1]["event"]["phase"] if manifest["samples"] else None
    if process.wait() != 0 or not manifest["samples"] or last_phase != "done":
        raise RuntimeError("Native renderer profile did not complete")
except BaseException as error:
    failed = error
    manifest["incomplete"] = True
    manifest["error"] = repr(error)
finally:
    poller.stop()
    if process.poll() is None:
        try:
            process.stdin.close()
        except OSError:
            pass
        try:
            process.wait(timeout=10)
        except subprocess.TimeoutExpired:
            process.terminate()
            process.wait(timeout=10)
    server.shutdown()
    manifest["series"] = poller.series
    manifest["environment"]["loadAverageEnd"] = [round(v, 2) for v in os.getloadavg()]
    manifest["warnings"] = sorted(manifest_warnings)
    samples = [s for s in manifest["samples"] if "footprint" in s]
    busiest = max((s["loadAverage"][0] for s in samples), default=0)
    cpus = int(manifest["environment"].get("logicalCpus") or 0)
    if cpus and busiest > cpus / 2:
        manifest["qualification"].setdefault("advisories", []).append(
            f"system load average reached {busiest:.1f} on {cpus} logical CPUs; CPU, energy and timing figures may be inflated by other work on this machine"
        )
    if samples:
        try:
            manifest["metrics"] = {name: round(value, 4) if isinstance(value, float) else value for name, value in lab_report.compute_metrics({**manifest, "samples": samples}).items()}
            manifest["humanSummary"] = lab_report.summarize({**manifest, "samples": samples})
        except Exception as error:  # a partial report is still worth keeping
            manifest["metricsError"] = repr(error)
    ordered = {key: manifest[key] for key in ("schema", "scope", "config", "sourceRevision", "revisionEvidence", "sourceDiffSha256", "platform", "inspectionEnabled", "panesPerTab", "hostPid", "environment", "qualification", "warnings", "incomplete", "error", "metrics", "metricsError", "humanSummary", "artifacts", "samples", "series", "nativeEvents") if key in manifest}
    report_path.write_text(lab_report.dump(ordered))

if "humanSummary" in manifest:
    print("\n" + manifest["humanSummary"])
if args.compare:
    print("\n" + lab_report.compare([lab_report.load(p) for p in args.compare], lab_report.load(report_path)))
print(f"\nSaved {report_path}")
if failed is not None:
    raise failed
if not manifest["qualification"]["qualified"]:
    print("Run failed qualification: keep the lab window visible/focused and rerun.", file=sys.stderr)
    raise SystemExit(2)
