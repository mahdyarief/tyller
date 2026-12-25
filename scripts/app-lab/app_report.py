"""Samples, metrics, human summaries and baseline comparison for app-lab reports.

CPU/energy intervals, tables and report (de)serialization are shared with the renderer lab
(`scripts/renderer-profile/lab_report.py`); everything else here is specific to the real
application: per-category footprint (WebKit malloc, IOSurface owned/shared/reclaimable, graphics)
per process, `vmmap` regions and the in-app diagnostics the scenario driver attached to each event.
"""

import json
import statistics
import sys
from pathlib import Path

_HERE = Path(__file__).resolve().parent
if str(_HERE) not in sys.path:
    sys.path.insert(0, str(_HERE))
_RENDERER_PROFILE = Path(__file__).resolve().parent.parent / "renderer-profile"
if str(_RENDERER_PROFILE) not in sys.path:
    sys.path.insert(0, str(_RENDERER_PROFILE))
import lab_report  # noqa: E402
from lab_report import MIB, interval, slope, table  # noqa: E402

from app_report_compact import (  # noqa: E402, F401
    KEY_CATEGORIES,
    ROLES,
    ROLE_LABELS,
    RUSAGE_KEYS,
    SCENARIOS,
    SHORT,
    _UNITS,
    _VMMAP_V_ROW,
    _category_row,
    _nonzero_categories,
    _prune,
    _size,
    categories_of,
    category_dirty,
    category_reclaimable,
    compact_footprint,
    compact_rusage,
    compact_vmmap,
    diag_of,
    phase_of,
    pool_of,
    qualify,
    role_mib,
    roles_in,
    sample_by_phase,
    scenario_of,
    slim_event,
    total_mib,
    usable,
    vmmap_graphics,
    vmmap_iosurfaces,
)
from app_report_metrics import (  # noqa: E402, F401
    SMOOTH_FIELDS,
    _counter_metrics,
    _event_samples,
    _footprint_metrics,
    _interval_metrics,
    _series_by_role,
    _series_metrics,
    _smooth_metrics,
    _timeline_metrics,
    compute_metrics,
    round_metrics,
    timeline_windows,
)

# ---------------------------------------------------------------------------------------------
# Human summary
# ---------------------------------------------------------------------------------------------


def _m(value: float | None, digits: int = 1) -> str:
    return "-" if value is None else f"{value:,.{digits}f}"


def _pairs_table(samples: list[dict], base: dict | None, name_of) -> str:
    roles = roles_in(samples)
    headers = ["phase"] + [ROLE_LABELS.get(r, r) for r in roles] + ["TOTAL", "delta", "WC malloc", "WC iosurf", "WC iosurf recl", "GPU iosurf", "GPU iosurf recl", "gfx WC/GPU", "pool"]
    rows, previous = [], base
    for sample in samples:
        pool = pool_of(sample)
        total = total_mib(sample)
        gfx_wc, gfx_gpu = vmmap_graphics(sample, "web_content"), vmmap_graphics(sample, "gpu")
        rows.append(
            [name_of(sample)]
            + [_m(role_mib(sample, r)) for r in roles]
            + [_m(total), "" if previous is None else f"{total - total_mib(previous):+.1f}"]
            + [
                _m(category_dirty(sample, "web_content", "WebKit malloc")),
                _m(category_dirty(sample, "web_content", "IOSurface")),
                _m(category_reclaimable(sample, "web_content", "IOSurface")),
                _m(category_dirty(sample, "gpu", "IOSurface")),
                _m(category_reclaimable(sample, "gpu", "IOSurface")),
                "-" if gfx_wc is None and gfx_gpu is None else f"{gfx_wc or 0:.0f}/{gfx_gpu or 0:.0f}",
                f"{pool.get('created', '-')}c/{pool.get('reused', '-')}r/{pool.get('destroyed', '-')}d" if pool else "-",
            ]
        )
        previous = sample
    return table(headers, rows)


def _interval_table(pairs: list[tuple[str, dict | None]], roles: list[str]) -> str:
    return lab_report._interval_table(pairs, roles)


def smooth_table(steps: list[dict]) -> str:
    head = ["gesture", "fps", "int p50", "p95", "max", "raf p95", "lag p95", "lag max", "age p50", "p95", "max", "reflow p50", "p95", "max", "stale%", "settle", "resz/pane", "crsr clip/n", "frozen ms", "max", ">1fr", "frz%", "blank", "erased", "redraw p50", "p95", "cost p95", "reallocs"]
    rows = [head]
    for sample in steps:
        smooth = (sample.get("event") or {}).get("smooth")
        if not isinstance(smooth, dict):
            continue
        f = lambda key, sub: (smooth.get(key) or {}).get(sub, 0)
        rows.append([
            phase_of(sample), f"{smooth['fps']:.1f}", f"{f('busyIntervalMs', 'p50'):.1f}", f"{f('busyIntervalMs', 'p95'):.1f}", f"{f('busyIntervalMs', 'max'):.1f}",
            f"{f('rafIntervalMs', 'p95'):.1f}", f"{f('rectLagMs', 'p95'):.1f}", f"{f('rectLagMs', 'max'):.1f}",
            f"{f('contentAgeMs', 'p50'):.0f}", f"{f('contentAgeMs', 'p95'):.0f}", f"{f('contentAgeMs', 'max'):.0f}", f"{f('reflowIntervalMs', 'p50'):.0f}", f"{f('reflowIntervalMs', 'p95'):.0f}", f"{f('reflowIntervalMs', 'max'):.0f}", f"{smooth['staleShare'] * 100:.0f}",
            str(smooth.get("settleMs", "-")), str(smooth.get("gridResizesMaxPane", "-")), f"{smooth.get('cursorClipped', 0)}/{smooth.get('cursorFrames', 0)}", str(smooth["frozenMs"]), str(smooth["frozenMaxMs"]), str(smooth["frozenOverFrame"]), f"{smooth['frozenShare'] * 100:.0f}",
            str(smooth["blankFrames"]), str(smooth["erasedPrompts"]), f"{f('redrawMs', 'p50'):.0f}", f"{f('redrawMs', 'p95'):.0f}", f"{f('frameCostMs', 'p95'):.1f}",
            ",".join(f"{r['costMs']:.0f}ms@{r['width']}x{r['height']}" for r in smooth.get("reallocs") or []) or "-",
        ])
    widths = [max(len(r[i]) for r in rows) for i in range(len(head))]
    return "\n".join("  " + "  ".join(c.rjust(w) for c, w in zip(r, widths)) for r in rows)


def summarize(report: dict) -> str:
    report = usable(report)
    scenario = scenario_of(report)
    samples = report["samples"]
    config = report.get("config") or {}
    scn = config.get("scenarioJson") or {}
    by_phase = sample_by_phase(report)
    metrics = compute_metrics(report)
    roles = roles_in(samples)
    out = [f"== app lab: {scenario}{('/' + scn['variant']) if scn.get('variant') else ''} ==" + (f" [{config.get('label')}]" if config.get("label") else "")]
    out.append(f"  source {str(report.get('sourceRevision'))[:12]}  profile {config.get('profile')}  qualified: {report.get('qualification', {}).get('qualified', 'n/a')}")
    out.append("  " + ", ".join(f"{k} {v}" for k, v in scn.items() if k not in ("localStorage", "name", "variant", "window", "live")) + f"; window {scn.get('window')}")
    if scn.get("localStorage"):
        out.append(f"  localStorage: {scn['localStorage']}")
    base = by_phase.get("baseline")
    if scenario in ("tabs", "occlusion", "resize", "split-drag"):
        rows_samples = []
        if base:
            rows_samples.append(base)
        if scenario == "tabs":
            body = [s for s in samples if phase_of(s).startswith("switch-")]
        elif scenario == "occlusion":
            body = [s for s in samples if phase_of(s).startswith("cycle-")]
        else:
            body = [s for s in samples if phase_of(s).split("-")[0] in ("shrink", "grow", "drag")]
        # Long runs: every row for the first 3 and last 3, then every 5th.
        shown = [s for i, s in enumerate(body) if i < 3 or i >= len(body) - 3 or (i + 1) % 5 == 0]
        tail = [by_phase[n] for n in ("cycles-complete", "resize-settled", "end+10s", "end+30s", "post-gc+2s", "post-gc+10s") if n in by_phase]
        out.append("\nFootprint (MiB). WC = WebContent; malloc = 'WebKit malloc' dirty (incl. compressed); iosurf = IOSurface dirty;")
        out.append("recl = IOSurface reclaimable (volatile, not in the footprint total); gfx = vmmap 'owned unmapped (graphics)'; pool = WebGPU canvases created/reused/destroyed:")
        out.append(_pairs_table(rows_samples + shown + tail, None, phase_of))
        if scenario == "tabs":
            out.append("\nGrowth per switch (MiB/switch, least squares): " + ", ".join(
                f"{k.split('.growth_mib_per_cycle.')[1] if '.growth_mib_per_cycle.' in k else 'total'} {v:+.3f}"
                for k, v in metrics.items() if k.startswith("tabs.switch.growth_mib_per_cycle")))
            if "tabs.switch.growth_first_to_last_mib" in metrics:
                out.append(f"Baseline -> last switch: {metrics['tabs.switch.growth_first_to_last_mib']:+.1f} MiB; after +30 s idle vs baseline: {metrics.get('footprint.settle_delta_vs_baseline_mib', float('nan')):+.1f} MiB")
        pairs = []
        for name in ("loop", "tail", "resize.drag"):
            seconds = metrics.get(f"{name}.seconds")
            if seconds is not None:
                pairs.append((name, _metrics_interval(metrics, name, roles)))
        if pairs:
            out.append("\nCPU% (of one core) and energy:")
            out.append(_interval_table(pairs, roles + (["workload"] if any("workload" in (p[1] or {}).get("cpu_pct", {}) for p in pairs) else [])))
        if scenario in ("resize", "split-drag"):
            out.append("\nSmoothness per gesture (page-side probe):")
            out.append(smooth_table([s for s in samples if phase_of(s).split("-")[0] in ("shrink", "grow", "drag")]))
    else:
        rows_samples = [s for s in samples if phase_of(s) in ("setup-complete", "measure-start", "measure-end")]
        out.append("\nFootprint (MiB):")
        out.append(_pairs_table(rows_samples, None, phase_of))
        window = _metrics_interval(metrics, "window", roles)
        out.append("\nCPU% (of one core) and energy over the measured window:")
        out.append(_interval_table([("measured window", window)], roles + (["workload"] if window and "workload" in window["cpu_pct"] else [])))
        for key in ("window.power_mw.total", "window.wakeups_per_s.total", "window.instructions_g_per_s", "renderer.gpu_submissions_per_s", "renderer.animation_frames_per_s", "renderer.idle_animation_frames_per_s", "renderer.timer_wakeups_per_s", "renderer.work_done_waits_per_s"):
            if key in metrics:
                out.append(f"  {key}: {metrics[key]:.2f}")
    out.append(f"\n  WASM: {metrics.get('wasm.instances', '-')} instances, {metrics.get('wasm.memory_mib', 0):.1f} MiB linear memory (peak {metrics.get('wasm.max_memory_mib', 0):.1f}); DOM elements {metrics.get('dom.elements', '-')}")
    qualification = report.get("qualification") or {}
    for advisory in qualification.get("advisories") or []:
        out.append(f"\nADVISORY: {advisory}")
    if qualification.get("failures"):
        out.append("\nQUALIFICATION FAILURES (results are not valid evidence):")
        for failure in qualification["failures"][:12]:
            out.append(f"  - {failure['phase']}: {'; '.join(failure['reasons'])}")
    out.append(f"\n  host {report.get('environment', {}).get('chip', '?')}; load average at start {report.get('environment', {}).get('loadAverageStart')}; end {report.get('environment', {}).get('loadAverageEnd')}")
    out.append(f"  scope: {report.get('scope')}")
    return "\n".join(out)


def _metrics_interval(metrics: dict, prefix: str, roles: list[str]) -> dict | None:
    seconds = metrics.get(f"{prefix}.seconds")
    if seconds is None:
        return None
    present = [r for r in roles + ["workload"] if f"{prefix}.cpu_pct.{r}" in metrics]
    return {
        "seconds": seconds,
        "cpu_pct": {r: metrics[f"{prefix}.cpu_pct.{r}"] for r in present},
        "cpu_pct_total": metrics.get(f"{prefix}.cpu_pct.app_total", metrics.get(f"{prefix}.cpu_pct.total", 0)),
        "window_server_cpu_pct": metrics.get(f"{prefix}.cpu_pct.window_server"),
        "energy_j_per_min": {r: metrics[f"{prefix}.energy_j_per_min.{r}"] for r in present if f"{prefix}.energy_j_per_min.{r}" in metrics},
        "energy_j_per_min_total": metrics.get(f"{prefix}.energy_j_per_min.total"),
    }


# ---------------------------------------------------------------------------------------------
# Comparison / IO
# ---------------------------------------------------------------------------------------------


def compare(baseline, candidate) -> str:
    baselines = baseline if isinstance(baseline, list) else [baseline]
    candidates = candidate if isinstance(candidate, list) else [candidate]
    base_metrics, cand_metrics = _median(baselines), _median(candidates)
    names = list(base_metrics) + [n for n in cand_metrics if n not in base_metrics]
    first, second = baselines[0], candidates[0]
    lines = [f"== comparison: {scenario_of(first)} (baseline {str(first.get('sourceRevision'))[:10]} x{len(baselines)} -> candidate {str(second.get('sourceRevision'))[:10]} x{len(candidates)}; medians when repeated) =="]
    if scenario_of(first) != scenario_of(second):
        lines.append("  warning: scenarios differ; matching metric names only")
    for key in ("scenarioJson",):
        a, b = (first.get("config") or {}).get(key), (second.get("config") or {}).get(key)
        if a != b:
            lines.append("  warning: scenario configuration differs (including localStorage toggles)")
    rows = []
    for name in names:
        a, b = base_metrics.get(name), cand_metrics.get(name)
        if a is None and b is None:
            continue
        delta = None if a is None or b is None else b - a
        percent = "" if delta is None or not a else f"{100 * delta / abs(a):+.1f}%"
        rows.append([name, _fmt(a), _fmt(b), "-" if delta is None else f"{delta:+,.2f}", percent])
    lines.append(table(["metric", "baseline", "candidate", "delta", "%"], rows))
    return "\n".join(lines)


def _fmt(value: float | None) -> str:
    if value is None:
        return "-"
    return f"{value:,.2f}" if abs(value) < 100000 else f"{value:,.0f}"


def _median(reports: list[dict]) -> dict[str, float]:
    per_report = [compute_metrics(r) for r in reports]
    names = [n for n in per_report[0] if all(n in other for other in per_report)]
    return {n: statistics.median(m[n] for m in per_report) for n in names}


def median_metrics(reports: list[dict]) -> dict[str, float]:
    return _median(reports)


load = lab_report.load
dump = lab_report.dump


def write_json(path: Path, value) -> None:
    Path(path).write_text(json.dumps(value, indent=1) + "\n")


def experiment_row(report: dict) -> list[str]:
    """One comparable line per report: where WebContent starts, ends, and what a forced GC returns."""
    samples = report["samples"]
    by_phase = {phase_of(s): s for s in samples}

    def wc(phase: str) -> float | None:
        sample = by_phase.get(phase)
        return None if sample is None else role_mib(sample, "web_content")

    def malloc(phase: str) -> float | None:
        sample = by_phase.get(phase)
        return category_dirty(sample, "web_content", "WebKit malloc") if sample and "footprint" in sample else None

    def iosurface(phase: str) -> float | None:
        sample = by_phase.get(phase)
        return category_dirty(sample, "web_content", "IOSurface") if sample and "footprint" in sample else None

    cycles = max((s["event"].get("cycle", 0) for s in samples), default=0)
    start, end, collected = wc("baseline"), wc("end+30s"), wc("post-gc+10s")
    metrics = report.get("metrics") or compute_metrics(report)
    resizes = None
    last = next((s for s in reversed(samples) if "cycle" in s["event"] and s["event"]["cycle"] > 0), None)
    if last:
        resizes = sum((x["surface"] or {}).get("backingStoreResizes", 0) for x in diag_of(last).get("ghosttySessions") or [])
        # One shared window canvas: the runtime counts its swapchain allocations (including the first).
        window = pool_of(last).get("backingStoreResizes")
        if window is not None:
            resizes = window

    def f(value, signed=False):
        return "-" if value is None else (f"{value:+.0f}" if signed else f"{value:.0f}")

    return [
        (report.get("config") or {}).get("label") or "",
        str(cycles),
        f(start), f(end), f(end - start if start is not None and end is not None else None, True),
        f(collected), f(collected - start if start is not None and collected is not None else None, True),
        f(malloc("baseline")), f(malloc("end+30s")), f(iosurface("baseline")), f(iosurface("end+30s")),
        "-" if resizes is None else str(resizes),
        f"{metrics.get('timeline.floor_growth_mib_per_cycle.web_content', float('nan')):+.2f}",
    ]


EXPERIMENT_HEADERS = ["run", "cycles", "WC start", "WC +30s", "delta", "WC after GC", "delta", "malloc 0", "malloc +30s", "iosurf 0", "iosurf +30s", "resizes", "floor MiB/cycle"]


if __name__ == "__main__":
    paths = [Path(p) for p in sys.argv[1:]]
    if not paths:
        raise SystemExit("usage: app_report.py REPORT.json [...]  (one comparable line per report; WebContent MiB)")
    rows = []
    for path in paths:
        row = experiment_row(load(path))
        row[0] = f"{path.stem.removeprefix('app-')}: {row[0]}"[:90]
        rows.append(row)
    print(table(EXPERIMENT_HEADERS, rows))
