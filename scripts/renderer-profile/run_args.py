"""Argument parsing, environment snapshot and qualification helpers for scripts/renderer-profile/run.py."""

import argparse
import os
import plistlib
import subprocess
from pathlib import Path

import procstats

LEGACY_PHASES = {"blank", "two-blank", "streamed", "switched", "resized", "repaint-start", "repainted", "hidden", "disposed", "done"}
SCOPE = (
    "Synthetic renderer in an isolated native WKWebView fed through the Ghostty model write API; "
    "not full Tyller, a real PTY, React, AI streaming, IPC, packaged-app behaviour, or "
    "cross-platform qualification. WindowServer CPU is whole-system (all windows), from ps, without energy."
)

def parse_args(description: str | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=description, formatter_class=argparse.RawDescriptionHelpFormatter, allow_abbrev=False)
    parser.add_argument("--workload", choices=["default", "occlusion", "canvas", "tabs", "move", "resize", "agents", "idle"], default="default")
    parser.add_argument("--output", type=Path, help="Scratch directory for build products (default: a temp directory)")
    parser.add_argument("--report", type=Path, help="Where to write the JSON report (default: <output>/report.json)")
    parser.add_argument("--source", type=Path, help="Optional baseline checkout; its node_modules must be installed")
    parser.add_argument("--revision", help="Commit label for a source archive without Git metadata")
    parser.add_argument("--label", help="Free-form label stored in the report")
    parser.add_argument("--reuse-build", action="store_true", help="Reuse dist/ and the app in --output when present")
    parser.add_argument("--inspect", action="store_true", help="Keep the final frame visible for three minutes (default workload only)")
    parser.add_argument("--panes", choices=[1, 4], type=int, default=1, help="Visible panes per tab (agents/idle: visible panes)")
    parser.add_argument("--compare", type=Path, nargs="+", metavar="BASELINE.json", help="Print deltas against this report (several repeated reports: per-metric medians)")
    parser.add_argument("--recompute", type=Path, nargs="+", metavar="REPORT.json", help="Recompute metrics and the human summary of existing reports from their raw samples, rewrite them and exit")
    parser.add_argument("--candidate", type=Path, nargs="+", metavar="CANDIDATE.json", help="With --compare: compare existing reports without running")
    # occlusion
    parser.add_argument("--occlusion-mode", choices=["orderout", "cover", "miniaturize", "none"], default="orderout", help="How the window is occluded (none: canvas workload only, leaves the window visible)")
    parser.add_argument("--cycles", type=int, default=40)
    parser.add_argument("--dwell-ms", type=int, default=3000, help="tabs workload: time spent on each tab per switch")
    parser.add_argument("--order", choices=["hide-first", "show-first"], default="hide-first", help="tabs workload: whether the outgoing tab releases its canvases before the incoming tab asks for them")
    parser.add_argument("--park-ms", help="Renderer tuning: idle WebGPU canvas parking delay in ms, or 'off' (renderers without the knob ignore it)")
    parser.add_argument("--variant", default="destroy", help="canvas workload: destroy, destroy-texture, remove-only, unconfigure-only, shrink-keep, unconfigure-keep, hide-keep, detach-keep (out of the DOM, still configured), resize-live (backing-store resizes with frames running), reconfigure (same canvas, new GPU device), webgl-destroy / webgl-keep (raw WebGL2 canvas)")
    parser.add_argument("--resize-steps", type=int, default=8, help="canvas workload, variant resize-live: backing-store resizes per cycle")
    parser.add_argument("--hidden-ms", type=int, help="Hold while occluded (default 3000; must exceed the 2 s reclaim delay)")
    parser.add_argument("--control-no-reclaim", action="store_true", help="Control experiment: hold only 1200 ms so the policy never reclaims, then expect no reclaim")
    parser.add_argument("--visible-ms", type=int, default=2000, help="Visible streaming time per cycle")
    parser.add_argument("--force-gc", choices=["none", "alloc", "private", "both"], default="none", help="Lab-only JS GC probe: allocation pressure, WebKit's private full-GC request, or both")
    parser.add_argument("--gc-when", choices=["end", "cycle", "both"], default="end", help="When to run the GC probe: after the final idle samples, in every hidden hold, or both")
    # move
    parser.add_argument("--steps", type=int, default=200)
    parser.add_argument("--jumps", type=int, default=50)
    parser.add_argument("--resize-mode", choices=["live", "plain"], default="live", help="resize workload: wrap each drag in NSView live-resize notifications like a user drag, or plain setFrame")
    parser.add_argument("--native-signal", action="store_true", help="resize workload: also tell the page when each drag starts and ends, like the NSWindow live-resize notifications the app forwards (renderers without the hook ignore it)")
    parser.add_argument("--no-gpu", action="store_true", help="resize workload: control run that drags the window with an empty page (no terminals, no WebGPU) to show what WebKit's live resize costs by itself")
    parser.add_argument("--idle-after", action="store_true", help="resize workload: stop all output when the last drag ends (idle terminals present no frames)")
    parser.add_argument("--scrollback-lines", type=int, default=3000, help="resize workload: lines written into each model before dragging (reflow cost)")
    parser.add_argument("--step-points", type=float, default=3)
    # agents / idle
    parser.add_argument("--hidden", type=int, default=8, help="Hidden models (agents/idle)")
    parser.add_argument("--duration", type=float, help="Measured seconds (agents default 60, idle default 30)")
    parser.add_argument("--warmup", type=float, default=5, help="Warm-up seconds before the measured window")
    parser.add_argument("--tick", type=float, default=0, help="Optional footprint sample interval inside the measured window (0 = start/end only)")
    parser.add_argument("--blink", type=int, choices=[0, 1], default=1, help="Terminal cursor blink (affects idle wakeups)")
    parser.add_argument("--vmmap", action=argparse.BooleanOptionalAction, default=None, help="Record `vmmap -summary` of the WebContent and GPU processes in every sample (default: on for occlusion and move)")
    parser.add_argument("--categories", action="store_true", help="Keep footprint's per-VM-category breakdown in every sample (slower; for diagnosis)")
    parser.add_argument("--instrument", type=int, choices=[0, 1], help="Lab-only canvas/texture lifecycle counters (default: on for occlusion, canvas and move; off for CPU workloads)")
    parser.add_argument("--poll-interval", type=float, default=1.0, help="Seconds between timeline counter samples")
    parser.add_argument("--wait-unlocked", type=float, default=0, metavar="SECONDS", help="If the login session is locked, poll this long for it to be unlocked before starting")
    parser.add_argument("--max-consecutive-failures", type=int, default=3, help="Abort a non-default workload after this many consecutive unqualified samples")
    parser.add_argument("--timeout", type=float, help="Hard host lifetime in seconds (default derived from the workload)")
    return parser.parse_args()

def session_locked() -> bool:
    """True while the login session shows the lock screen (the benchmark window cannot be visible)."""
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

def sh(*command: str) -> str:
    result = subprocess.run(command, capture_output=True, text=True)
    return result.stdout.strip() if result.returncode == 0 else ""


def environment() -> dict:
    return {
        "chip": sh("sysctl", "-n", "machdep.cpu.brand_string"),
        "logicalCpus": sh("sysctl", "-n", "hw.ncpu"),
        "memoryBytes": sh("sysctl", "-n", "hw.memsize"),
        "macOS": sh("sw_vers", "-productVersion"),
        "build": sh("sw_vers", "-buildVersion"),
        "power": sh("pmset", "-g", "batt").splitlines()[0] if sh("pmset", "-g", "batt") else "",
        "thermal": sh("pmset", "-g", "therm"),
        "rusageFlavor": "RUSAGE_INFO_V6 (V4 fallback)",
        "machTimebase": f"{procstats._timebase.numer}/{procstats._timebase.denom}",
        "loadAverageStart": [round(v, 2) for v in os.getloadavg()],
    }

def qualify(phase: str, event: dict, args: argparse.Namespace, expect_reclaim: bool) -> list[str]:
    """Reasons this sample is not valid evidence for the phase it claims to measure."""
    if phase in ("blank", "done"):
        return []
    native = event.get("native") or {}
    reasons = []
    if event.get("step") == "hidden" and args.occlusion_mode != "none":
        hide = event.get("hide") or {}
        if not hide.get("ok") or not hide.get("occluded"):
            reasons.append(f"window was not occluded by '{hide.get('mode')}'")
        if native.get("occlusionVisible"):
            reasons.append("AppKit still reports the window visible during the hold")
        if event.get("visibility") != "hidden":
            reasons.append(f"document.visibilityState={event.get('visibility')} during the hold")
        reclaimed = event.get("reclaimedThisCycle", 0)
        if args.workload == "canvas":
            return reasons
        if expect_reclaim and reclaimed < 1:
            reasons.append("presentation policy did not publish reclaim during the hold")
        if not expect_reclaim and reclaimed > 0:
            reasons.append("presentation policy reclaimed during a control hold that must not reclaim")
        return reasons
    if args.workload == "occlusion" and event.get("step") == "visible" and "hiddenDiag" in event:
        # Control run: the hold was not sampled, so reclaim is judged over the whole cycle.
        hide = event.get("hide") or {}
        if not hide.get("ok") or not hide.get("occluded"):
            reasons.append(f"window was not occluded by '{hide.get('mode')}'")
        if not expect_reclaim and event.get("reclaimedThisCycle", 0) > 0:
            reasons.append("presentation policy reclaimed during a control cycle that must not reclaim")
    if not native.get("appActive"):
        reasons.append("application is not active")
    if not native.get("key"):
        reasons.append("benchmark window is not key")
    if not native.get("occlusionVisible"):
        reasons.append("window is occluded")
    if event.get("visibility") != "visible":
        reasons.append(f"document.visibilityState={event.get('visibility')}")
    gpu = event.get("gpu") or {}
    if gpu and not gpu.get("windowFocused"):
        reasons.append("renderer reports the window unfocused")
    if any(s.get("visible") and s.get("documentSuspended") for s in event.get("surfaces") or []):
        reasons.append("a visible surface is suspended")
    show = event.get("show")
    if show is not None and not show.get("ok"):
        reasons.append("window did not return to visible+key after show")
    return reasons
