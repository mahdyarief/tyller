"""Argument parsing, build, profile isolation and HTTP handshake helpers for scripts/app-lab/run.py."""

import argparse
import http.server
import json
import os
import queue
import shutil
import subprocess
import tempfile
import threading
import time
from pathlib import Path

import app_report
import procstats

HERE = Path(__file__).resolve().parent
IDENTIFIER = "io.github.mahdyarief.tyller.app-lab"
PRODUCT_NAME = "Tyller App Lab"
MAX_ATTEMPTS = 3
LOCK_PATH = Path(tempfile.gettempdir()) / "tyller-app-lab.lock"
SCOPE = (
    "The real Tyller application (bench build: full application shell, real PTYs and tabs, real window) "
    "in an isolated profile, driven by an in-app scenario driver; process pids come from the "
    "webview itself. A synthetic coding-agent program runs in the PTYs. Single machine, "
    "single display; not packaged-app signing, other users' fonts/shell config or cross-platform."
)

def parse_args(description: str | None = None) -> argparse.Namespace:
    p = argparse.ArgumentParser(description=description, formatter_class=argparse.RawDescriptionHelpFormatter, allow_abbrev=False)
    p.add_argument("--scenario", choices=list(app_report.SCENARIOS))
    p.add_argument("--variant", default=None, help="tabs: 2 (default) or 4")
    p.add_argument("--source", type=Path, help="source tree to build (default: this checkout; see export-tree.sh)")
    p.add_argument("--revision", help="label for a source tree without Git metadata")
    p.add_argument("--target-dir", type=Path, help="cargo target dir (default: app-lab-target-<profile> next to --output); use a private one so the shared src-tauri/target lock is not contended")
    p.add_argument("--profile", choices=["release", "debug"], default="release", help="release (default): what users run, with the bench feature")
    p.add_argument("--build-only", action="store_true")
    p.add_argument("--reuse-build", action="store_true", help="reuse the frontend and app already built for this source/profile")
    p.add_argument("--app", type=Path, help="run this prebuilt bench .app instead of building")
    p.add_argument("--output", type=Path, help="scratch directory (default: a temp directory)")
    p.add_argument("--report", type=Path, help="JSON report path (default: <output>/report.json)")
    p.add_argument("--label", help="free-form label stored in the report")
    p.add_argument("--toggle", action="append", default=[], metavar="NAME=VALUE", help="experiment toggle: localStorage tyller:bench:NAME (repeatable)")
    p.add_argument("--local-storage", action="append", default=[], metavar="KEY=VALUE", help="raw localStorage entry (VALUE 'null' removes), e.g. tyller:terminal-canvas-park-ms=off")
    p.add_argument("--window", default="1280x820", help="window size in points, WxH")
    p.add_argument("--instrument", action="store_true", help="patch WebGPU/DOM prototypes with lifecycle counters (calls, wrappers created/finalized, canvas re-parenting); compare with an uninstrumented run")
    p.add_argument("--gc", nargs="?", const="private", choices=["private", "alloc"], help="after the idle tail, request a full garbage collection and sample +2 s/+10 s: 'private' (default) is WebKit's testing SPI, 'alloc' is allocation pressure from the page (what an in-app valve could do)")
    p.add_argument("--tick", type=float, help="idle, fs-churn: take a full sample (with the layer tree and the page event log) every this many seconds (fs-churn default 30)")
    p.add_argument("--unfocused", action="store_true", help="fs-churn: after measure-start move Finder to the front, so the window stays visible but is not key (an app left behind another one)")
    p.add_argument("--no-churn", action="store_true", help="fs-churn: do not start the file-system churn (dev server and explorer only)")
    p.add_argument("--churn-args", default="", help="fs-churn: extra arguments for scripts/app-lab/fs-churn.mjs run (--build-every S, --build-files N, --build-seconds S, --seed N)")
    p.add_argument("--hold-tab", type=int, help="tabs: index of the tab shown at baseline (and for the whole run with --no-switch), in creation order")
    p.add_argument("--valve", metavar="EVERY_S:CHUNKS:MB", help="mitigation probe: every EVERY_S seconds the page allocates CHUNKS zero-filled ArrayBuffers of MB MiB to push JavaScriptCore into a full GC (tabs scenario)")
    p.add_argument("--probe", choices=["blur", "readonly", "caret-transparent", "caret-animation-manual", "zero-size", "clip", "display-contents", "selection", "selection-nofocus-div"], help="idle: remove one suspected source of idle display refreshes before measuring")
    p.add_argument("--no-switch", action="store_true", help="tabs control: same loop, timing, samples and workload, but never switch tabs")
    p.add_argument("--vibrancy", choices=["on", "off"], help="set the window vibrancy preference through the app's own store before the scenario (default: the app default, off)")
    p.add_argument("--cwd-shell", type=Path, help="working directory of shell tabs; the app is launched in it, so the first tab and the file explorer start there (default: the isolated HOME)")
    p.add_argument("--cwd-agent", type=Path, help="working directory of agent tabs (different directories make the explorer and git panel follow each tab switch)")
    p.add_argument("--agent-args", default="", help="extra arguments for scripts/app-lab/agent-sim.mjs")
    p.add_argument("--cycles", type=int)
    p.add_argument("--dwell-ms", type=int, default=3000)
    p.add_argument("--hidden-ms", type=int, default=3000)
    p.add_argument("--visible-ms", type=int, default=2000)
    p.add_argument("--duration", type=float, help="measured seconds (agents-steady default 60, idle default 30)")
    p.add_argument("--warmup", type=float, default=5)
    p.add_argument("--hidden-agents", type=int, default=6)
    p.add_argument("--steps", type=int, default=120)
    p.add_argument("--step-points", type=float, default=4)
    p.add_argument("--step-interval-ms", type=float, default=16)
    p.add_argument("--drag-seconds", type=float, help="split-drag: seconds of divider motion per drag (default 6)")
    p.add_argument("--drag-amplitude", type=float, help="split-drag: sweep amplitude as a share of the split axis (default 0.2)")
    p.add_argument("--mouse-hz", type=float, help="split-drag: mouse sample rate (default 125)")
    p.add_argument("--grow-first", action="store_true", help="resize: grow the window before shrinking it (past the size the canvas was allocated for)")
    p.add_argument("--resize-mode", choices=["live", "plain"], default="live")
    p.add_argument("--vmmap", action=argparse.BooleanOptionalAction, default=None, help="`vmmap -summary` of WebContent and GPU per sample (default: on for tabs/resize/occlusion; it briefly suspends the target)")
    p.add_argument("--iosurfaces", action="store_true", help="list the IOSurface regions of WebContent and GPU (`vmmap -v`: count, sizes, volatile) in every full sample")
    p.add_argument("--categories", action=argparse.BooleanOptionalAction, default=True, help="keep footprint's per-category breakdown (default on)")
    p.add_argument("--poll-interval", type=float, default=1.0, help="seconds between timeline counter samples (phys_footprint, CPU, energy per process)")
    p.add_argument("--sampling", choices=["full", "light"], default="full", help="full: footprint+vmmap after every event (they briefly suspend the target and perturb it); light: only every --full-every-th cycle and the non-cycle phases are sampled with them, the rest rely on the cheap timeline (use a small --poll-interval)")
    p.add_argument("--light-phases", default=r"^(switch-\d+|cycle-\d+-(hidden|visible)|shrink-\d+|grow-\d+|drag-\d+)$", help="light sampling: regular expression of the phases that get only the cheap counters (every other phase, setup, the tail and GC samples, is sampled in full)")
    p.add_argument("--full-every", type=int, default=10, help="light sampling: still take a full sample every N cycles")
    p.add_argument("--wait-unlocked", type=float, default=0, metavar="SECONDS")
    p.add_argument("--wait-exclusive", type=float, default=1800, metavar="SECONDS", help="wait this long while another benchmark window (renderer-lab, app-lab) is running")
    p.add_argument("--max-consecutive-failures", type=int, default=3)
    p.add_argument("--timeout", type=float, help="hard lifetime of the app in seconds (default derived)")
    p.add_argument("--compare", type=Path, nargs="+", metavar="BASELINE.json")
    p.add_argument("--candidate", type=Path, nargs="+", metavar="CANDIDATE.json", help="with --compare: compare existing reports without running")
    p.add_argument("--recompute", type=Path, nargs="+", metavar="REPORT.json", help="recompute metrics and summary of existing reports")
    return p.parse_args()

def sh(*command: str) -> str:
    result = subprocess.run(command, capture_output=True, text=True)
    return result.stdout.strip() if result.returncode == 0 else ""


def session_locked() -> bool:
    import plistlib

    result = subprocess.run(["ioreg", "-n", "Root", "-d1", "-a"], capture_output=True)
    try:
        tree = plistlib.loads(result.stdout)
    except Exception:
        return False
    stack = [tree]
    while stack:
        node = stack.pop()
        if isinstance(node, dict):
            if node.get("CGSSessionScreenIsLocked") is True:
                return True
            stack.extend(node.values())
        elif isinstance(node, list):
            stack.extend(node)
    return False


def other_benchmarks() -> list[str]:
    """Benchmark windows that would steal focus or distort CPU from this one."""
    found = []
    for pid, (_, command) in procstats.process_table().items():
        name = os.path.basename(command)
        if name == "renderer-lab" or (name == "tyller" and "Tyller App Lab" in command and pid != os.getpid()):
            found.append(f"{name}[{pid}]")
    return found

# ---------------------------------------------------------------------------------------------
# Build
# ---------------------------------------------------------------------------------------------


def build(args, source: Path, output: Path, target_dir: Path) -> Path:
    """Frontend with TYLLER_BENCH=1, then the Tauri bundle with the `bench` feature. Returns the .app."""
    dist = output / "dist"
    bundle_dir = target_dir / args.profile / "bundle/macos"
    app = bundle_dir / f"{PRODUCT_NAME}.app"
    if args.reuse_build and app.exists() and (dist / "index.html").exists():
        print(f"Reusing {app}", flush=True)
        return app
    config = output / "tauri.conf.json"
    config.write_text(json.dumps({
        "productName": PRODUCT_NAME,
        "identifier": IDENTIFIER,
        "build": {"beforeBuildCommand": "", "frontendDist": str(dist)},
        "bundle": {"createUpdaterArtifacts": False},
    }))
    env = {**os.environ, "TYLLER_BENCH": "1", "TYLLER_BENCH_IDENTIFIER": IDENTIFIER, "CARGO_TARGET_DIR": str(target_dir)}
    started = time.monotonic()
    with (output / "build.log").open("w") as log:
        print("Building the CLI sidecar...", flush=True)
        cli = ["node", str(source / "scripts/build-cli.mjs")]
        if args.profile == "release":
            cli.append("--release")
        subprocess.run(cli, cwd=source, env=env, stdout=log, stderr=log, check=True)
        frontend_started = time.monotonic()
        print("Building the frontend (TYLLER_BENCH=1)...", flush=True)
        # Historical exported revisions used a root Vite project.
        frontend = ["web"] if (source / "web/src/features/bench/driver.ts").exists() else []
        subprocess.run([str(source / "node_modules/.bin/vite"), "build", *frontend, "--outDir", str(dist), "--emptyOutDir"], cwd=source, env=env, stdout=log, stderr=log, check=True)
        frontend_s = time.monotonic() - frontend_started
        print("Building the app (cargo %s, feature bench)..." % args.profile, flush=True)
        command = [str(source / "node_modules/.bin/tauri"), "build", "--bundles", "app", "--features", "bench", "--config", str(config)]
        if args.profile == "debug":
            command.append("--debug")
        subprocess.run(command, cwd=source, env=env, stdout=log, stderr=log, check=True)
    print(f"Built in {time.monotonic() - started:.0f}s (frontend {frontend_s:.0f}s)", flush=True)
    (output / "build-seconds.json").write_text(json.dumps({"frontend": frontend_s, "total": time.monotonic() - started}))
    if not app.exists():
        raise RuntimeError(f"build produced no {app}")
    return app


# ---------------------------------------------------------------------------------------------
# Profile isolation
# ---------------------------------------------------------------------------------------------


def clean_profile(home: Path) -> None:
    """Removes everything a previous run left for the bench identifier (never the product's)."""
    assert IDENTIFIER != "io.github.mahdyarief.tyller"
    shutil.rmtree(home, ignore_errors=True)
    # WebKit, Tauri and cfprefsd may resolve the user's real library even with HOME overridden.
    import pwd

    real = Path(pwd.getpwuid(os.getuid()).pw_dir)
    for base in (real / "Library/Application Support", real / "Library/WebKit", real / "Library/Caches", real / "Library/HTTPStorages", real / "Library/Saved Application State", real / "Library/Preferences"):
        for name in (IDENTIFIER, f"{IDENTIFIER}.savedState", f"{IDENTIFIER}.plist"):
            target = base / name
            if target.is_dir():
                shutil.rmtree(target, ignore_errors=True)
            elif target.exists():
                target.unlink()
    home.mkdir(parents=True, exist_ok=True)


def descendants(root: int, table: dict[int, tuple[int, str]]) -> list[int]:
    children: dict[int, list[int]] = {}
    for pid, (ppid, _) in table.items():
        children.setdefault(ppid, []).append(pid)
    found, stack = [], [root]
    while stack:
        for child in children.get(stack.pop(), []):
            found.append(child)
            stack.append(child)
    return found


# ---------------------------------------------------------------------------------------------
# Orchestration
# ---------------------------------------------------------------------------------------------


class ReportServer:
    """Receives phase events. A handler thread blocks until the main thread has sampled."""

    def __init__(self):
        self.events: queue.Queue = queue.Queue()
        self.log: list[str] = []
        outer = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *a):
                pass

            def _cors(self):
                self.send_header("Access-Control-Allow-Origin", "*")
                self.send_header("Access-Control-Allow-Headers", "*")

            def do_OPTIONS(self):
                self.send_response(204)
                self._cors()
                self.end_headers()

            def do_POST(self):
                body = self.rfile.read(int(self.headers.get("Content-Length", "0")))
                if self.path == "/log":  # page errors and console output, no sampling handshake
                    outer.log.append(body.decode("utf-8", "replace"))
                    self.send_response(204)
                    self._cors()
                    self.end_headers()
                    return
                done = threading.Event()
                reply: dict = {}
                try:
                    outer.events.put((json.loads(body), done, reply))
                except ValueError:
                    pass
                done.wait(900)
                payload = json.dumps(reply).encode()
                self.send_response(200)
                self._cors()
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(payload)))
                self.end_headers()
                self.wfile.write(payload)

        self.httpd = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.httpd.daemon_threads = True
        threading.Thread(target=self.httpd.serve_forever, daemon=True).start()

    @property
    def url(self) -> str:
        return f"http://127.0.0.1:{self.httpd.server_port}"

def scenario_json(args) -> dict:
    width, height = (float(v) for v in args.window.lower().split("x"))
    node = shutil.which("node")
    if not node:
        raise SystemExit("node is required for the synthetic agent")
    agent = f"exec {node} {HERE / 'agent-sim.mjs'} {args.agent_args}".strip()
    local = {}
    for entry in args.local_storage:
        key, _, value = entry.partition("=")
        local[key] = None if value == "null" else value
    for entry in args.toggle:
        key, _, value = entry.partition("=")
        local[f"tyller:bench:{key}"] = value or "1"
    scenario = {
        "name": args.scenario, "variant": args.variant, "agentCommand": agent,
        "window": {"width": width, "height": height},
        "dwellMs": args.dwell_ms, "hiddenMs": args.hidden_ms, "visibleMs": args.visible_ms,
        "warmupS": args.warmup, "hiddenAgents": args.hidden_agents,
        "steps": args.steps, "stepPoints": args.step_points, "stepIntervalMs": args.step_interval_ms,
        "live": args.resize_mode == "live", "localStorage": local,
        "cwds": {k: str(v.resolve()) for k, v in (("shell", args.cwd_shell), ("agent", args.cwd_agent)) if v} or None,
        "gc": args.gc,
        "noSwitch": True if args.no_switch else None,
        "probe": args.probe,
        "valve": dict(zip(("everyS", "chunks", "chunkMb"), (float(v) for v in args.valve.split(":")))) if args.valve else None,
        "holdTab": args.hold_tab,
        "growFirst": True if args.grow_first else None,
        "dragS": args.drag_seconds, "dragAmplitude": args.drag_amplitude, "mouseHz": args.mouse_hz,
        "instrument": True if args.instrument else None,
        "tickS": args.tick if args.tick is not None else (30 if args.scenario == "fs-churn" else None),
        "unfocused": True if args.unfocused else None,
        "prefs": {"windowVibrancy": args.vibrancy == "on"} if args.vibrancy else None,
    }
    defaults = {"tabs": 40, "occlusion": 20, "resize": 3, "split-drag": 3}
    if args.cycles is not None or args.scenario in defaults:
        scenario["cycles"] = args.cycles if args.cycles is not None else defaults[args.scenario]
    if args.duration is not None:
        scenario["durationS"] = args.duration
    return {k: v for k, v in scenario.items() if v is not None}


def host_timeout(args, scenario: dict) -> float:
    if args.timeout is not None:
        return args.timeout
    name = args.scenario
    if name == "tabs":
        return scenario["cycles"] * (scenario["dwellMs"] / 1000 + 12) + 240
    if name == "occlusion":
        return scenario["cycles"] * ((scenario["hiddenMs"] + scenario["visibleMs"]) / 1000 + 12) + 240
    if name == "resize":
        return scenario["cycles"] * 40 + 300
    if name == "split-drag":
        return scenario["cycles"] * (scenario.get("dragS", 6) + 30) + 360
    return (scenario.get("durationS") or 60) + args.warmup + 240

def footprint_of(ids: list[int], path: Path, categories: bool) -> dict:
    command = ["footprint", "--swapped", "-j", str(path)]
    if not categories:
        command.insert(1, "--noCategories")
    for pid in ids:
        command += ["-p", str(pid)]
    subprocess.run(command, stdout=subprocess.DEVNULL, check=True)
    footprint = json.loads(path.read_text())
    path.unlink(missing_ok=True)
    if footprint.get("errors"):
        raise RuntimeError(footprint["errors"])
    return footprint
