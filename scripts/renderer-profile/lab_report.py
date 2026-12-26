"""Metrics, human summaries and baseline comparison for renderer lab reports.

Everything here is derived from the raw samples stored in a report, so a report written by an
older lab revision (footprint samples only) can still be compared where metrics overlap.
"""

import json
import math
import sys
from pathlib import Path

_HERE = Path(__file__).resolve().parent
if str(_HERE) not in sys.path:
    sys.path.insert(0, str(_HERE))

from procstats import ROLE_LABEL, ROLE_ORDER  # noqa: E402, F401
from lab_report_intervals import (  # noqa: E402, F401
    MIB,
    _counters,
    aggregate,
    footprint_by_role,
    graphics_mib,
    interval,
    label,
    phase_of,
    pool_of,
    roles_present,
    sample_by_phase,
    slope,
    total_bytes,
    usable,
    workload_of,
)
from lab_report_metrics import (  # noqa: E402, F401
    _add_interval_metrics,
    _cycle_samples,
    _footprint_metrics,
    _pool_metrics,
    _resize_metrics,
    _surface_total,
    compute_metrics,
)

# ---------------------------------------------------------------------------------------------
# Human summaries
# ---------------------------------------------------------------------------------------------

def table(headers: list[str], rows: list[list[str]], indent: str = "  ") -> str:
    widths = [max(len(str(row[i])) for row in [headers] + rows) for i in range(len(headers))]
    lines = []
    for index, row in enumerate([headers] + rows):
        cells = [str(cell).ljust(widths[0]) if i == 0 else str(cell).rjust(widths[i]) for i, cell in enumerate(row)]
        lines.append(indent + "  ".join(cells))
        if index == 0:
            lines.append(indent + "  ".join("-" * w for w in widths))
    return "\n".join(lines)


def _mib(value: float | None) -> str:
    return "-" if value is None else f"{value:,.1f}"


def _gfx(sample: dict) -> str:
    web, gpu = graphics_mib(sample, "web_content"), graphics_mib(sample, "gpu")
    return "-" if web is None and gpu is None else f"{web or 0:,.0f}/{gpu or 0:,.0f}"


def _footprint_row(sample: dict, roles: list[str], name: str | None = None, previous: dict | None = None) -> list[str]:
    values = footprint_by_role(sample)
    total = total_bytes(sample) / MIB
    row = [name or phase_of(sample)] + [_mib(values.get(role, 0) / MIB) for role in roles] + [_mib(total)]
    row.append("" if previous is None else f"{total - total_bytes(previous) / MIB:+,.1f}")
    return row


def _interval_rows(pairs: list[tuple[str, dict | None]], roles: list[str]) -> list[list[str]]:
    rows = []
    for name, value in pairs:
        if not value:
            continue
        row = [name, f"{value['seconds']:.1f}"]
        row += [f"{value['cpu_pct'].get(role, 0):.2f}" for role in roles]
        row.append(f"{value['cpu_pct_total']:.2f}")
        row.append("-" if value.get("window_server_cpu_pct") is None else f"{value['window_server_cpu_pct']:.2f}")
        row += ["-" if role not in value["energy_j_per_min"] else f"{value['energy_j_per_min'][role]:.2f}" for role in roles]
        row.append("-" if value.get("energy_j_per_min_total") is None else f"{value['energy_j_per_min_total']:.2f}")
        rows.append(row)
    return rows


def _interval_table(pairs: list[tuple[str, dict | None]], roles: list[str]) -> str:
    headers = ["interval", "sec"] + [f"cpu% {label(r)}" for r in roles] + ["cpu% sum", "cpu% WS"] + [f"J/min {label(r)}" for r in roles] + ["J/min sum"]
    rows = _interval_rows(pairs, roles)
    return table(headers, rows) if rows else "  (no CPU/energy counters in this report)"


def summarize(report: dict) -> str:
    report = usable(report)
    workload = workload_of(report)
    samples = report["samples"]
    roles = roles_present(samples)
    config = report.get("config") or {}
    out = [f"== renderer lab: {workload} ==" + (f" [{config.get('label')}]" if config.get("label") else "")]
    out.append(f"  source {report.get('sourceRevision')}  diff {str(report.get('sourceDiffSha256'))[:12]}  qualified: {report.get('qualification', {}).get('qualified', 'n/a')}")
    headers = ["phase"] + [label(r) for r in roles] + ["TOTAL MiB", "delta"]
    by_phase = sample_by_phase(report)

    if workload in ("occlusion", "canvas", "tabs"):
        mode = config.get("occlusionMode", "orderout")
        if workload == "canvas":
            out.append(f"  raw WebGPU canvas probe, variant '{config.get('variant')}' (no Tyller renderer)")
        if workload == "tabs":
            out.append(f"  one-pane tab <-> four-pane tab; cycles {config.get('cycles')}; dwell {config.get('dwellMs')} ms on each tab per switch; {config.get('order') or 'hide-first'}" + (f"; park {config.get('parkMs')}" if config.get('parkMs') else ""))
        else:
            out.append(f"  mode {mode}; panes/tab {config.get('panes')}; cycles {config.get('cycles')}; hidden {config.get('hiddenMs')} ms; visible {config.get('visibleMs')} ms"
                   + ("; CONTROL (no reclaim expected)" if config.get("controlNoReclaim") else "")
                   + (f"; forced GC {config.get('forceGc')} ({config.get('gcWhen')})" if config.get("forceGc") not in (None, "none") else ""))
        rows = []
        previous = by_phase.get("baseline")
        if previous:
            rows.append(_footprint_row(previous, roles, "baseline"))
        hidden = dict(_cycle_samples(report, "hidden"))
        for cycle, sample in _cycle_samples(report, "visible"):
            event = sample["event"]
            canvases = event.get("canvases") or {}
            row = _footprint_row(sample, roles, f"cycle {cycle} visible", previous)
            hs = hidden.get(cycle)
            hidden_total = _mib(total_bytes(hs) / MIB) if hs else "-"
            row += [_gfx(sample), hidden_total, f"{canvases.get('contextCreated', '-')}/{canvases.get('contextFinalized', '-')}", f"{canvases.get('textureAcquired', '-')}/{canvases.get('textureFinalized', '-')}", str(canvases.get("domCanvases", "-")), str((event.get("presentation") or {}).get("reclamations", "-"))]
            rows.append(row)
            previous = sample
        for name in ("cycles-complete", "end+10s", "end+30s", "post-gc+2s", "post-gc+10s", "post-gc+30s"):
            if name in by_phase:
                canvases = by_phase[name]["event"].get("canvases") or {}
                rows.append(_footprint_row(by_phase[name], roles, name, previous) + [_gfx(by_phase[name]), "-", f"{canvases.get('contextCreated', '-')}/{canvases.get('contextFinalized', '-')}", f"{canvases.get('textureAcquired', '-')}/{canvases.get('textureFinalized', '-')}", str(canvases.get("domCanvases", "-")), "-"])
                previous = by_phase[name]
        width = len(headers)
        rows = [row + [""] * (width + 6 - len(row)) for row in rows]
        out.append("\nFootprint after each cycle (MiB; hidden = total sampled at the end of the hidden hold;")
        out.append("ctx/tex = WebGPU canvas contexts and swapchain textures created/finalized by JS GC; DOM = canvases in the document;")
        out.append("gfx = vmmap 'owned unmapped (graphics)' of WebContent/GPU, MiB, when recorded):")
        out.append(table(headers + ["gfx WC/GPU", "hidden", "ctx new/gc", "tex new/gc", "DOM", "reclaims"], rows))
        metrics = compute_metrics(report)
        out.append("\nCycles occluded / reclaimed by the presentation policy: {} / {} of {}".format(int(metrics.get("cycles.occluded", 0)), int(metrics.get("cycles.reclaimed", 0)), config.get("cycles")))
        if "footprint.growth_mib_per_cycle" in metrics:
            out.append("Visible-footprint trend: {:+.2f} MiB/cycle; first->last visible {:+.1f} MiB".format(metrics["footprint.growth_mib_per_cycle"], metrics.get("footprint.growth_total_mib", float("nan"))))
        if "pool.created" in metrics:
            out.append("Renderer canvas pool: created {}, reused {}, reconfigured {}, destroyed {}; backing-store resizes {}".format(
                metrics.get("pool.created"), metrics.get("pool.reused"), metrics.get("pool.reconfigured"), metrics.get("pool.destroyed"), metrics.get("renderer.backing_store_resizes", "-")))
        pairs = [("hidden holds", None), ("visible streams", None)]
        pairs = []
        for name in ("hidden", "visible", "cycles"):
            seconds = metrics.get(f"{name}.seconds")
            if seconds is None:
                continue
            pairs.append((name, {
                "seconds": seconds,
                "cpu_pct": {r: metrics.get(f"{name}.cpu_pct.{r}", 0) for r in roles},
                "cpu_pct_total": metrics.get(f"{name}.cpu_pct.total", 0),
                "window_server_cpu_pct": metrics.get(f"{name}.cpu_pct.window_server"),
                "energy_j_per_min": {r: metrics[f"{name}.energy_j_per_min.{r}"] for r in roles if f"{name}.energy_j_per_min.{r}" in metrics},
                "energy_j_per_min_total": metrics.get(f"{name}.energy_j_per_min.total"),
            }))
        out.append("\nCPU / energy, time-weighted over all cycles:")
        out.append(_interval_table(pairs, roles))
    elif workload in ("move", "resize"):
        out.append(f"  steps {config.get('steps')}, jumps {config.get('jumps')}")
        rows, previous = [], None
        for sample in samples:
            if phase_of(sample) in ("blank", "done"):
                continue
            rows.append(_footprint_row(sample, roles, None, previous))
            previous = sample
        out.append("\nFootprint by phase (MiB):")
        out.append(table(headers, rows))
        pairs = []
        steps = [s for s in samples if phase_of(s).startswith("steps-") and phase_of(s) != "steps-settled"]
        jumps = [s for s in samples if phase_of(s).startswith("jumps-") and phase_of(s) != "jumps-settled"]
        if "baseline" in by_phase and steps:
            pairs.append((f"{config.get('steps')} steps", interval(by_phase["baseline"], steps[-1])))
        if "steps-settled" in by_phase and jumps:
            pairs.append((f"{config.get('jumps')} jumps", interval(by_phase["steps-settled"], jumps[-1])))
        out.append("\nCPU / energy:")
        out.append(_interval_table(pairs, roles))
        metrics = compute_metrics(report)
        out.append("\nJS: WebGPU contexts created {} / finalized {}; reclamations {}; native didMove {}, occlusion changes {}".format(
            metrics.get("js.contextCreated", "-"), metrics.get("js.contextFinalized", "-"), metrics.get("js.reclamations", "-"), metrics.get("native.didMove", "-"), metrics.get("native.occlusionChanges", 0)))
        if "pool.created" in metrics:
            out.append("Renderer canvas pool: created {}, reused {}, reconfigured {}, destroyed {}; backing-store resizes {}".format(
                metrics.get("pool.created"), metrics.get("pool.reused"), metrics.get("pool.reconfigured"), metrics.get("pool.destroyed"), metrics.get("renderer.backing_store_resizes", "-")))
        if "resize.gestures" in metrics:
            out.append("Resize gestures {}: peak WebContent {:.1f} MiB, peak total {:.1f} MiB; backing-store resizes per gesture max {} mean {:.1f}{}".format(
                metrics["resize.gestures"], metrics["resize.peak_web_content_mib"], metrics["resize.peak_total_mib"],
                metrics.get("resize.backing_store_resizes_per_gesture.max", "-"), metrics.get("resize.backing_store_resizes_per_gesture.mean", 0),
                "; grid resizes per gesture mean {:.1f} (deferred {:.1f})".format(metrics["resize.grid_resizes_per_gesture.mean"], metrics.get("resize.deferred_grid_resizes_per_gesture.mean", 0)) if "resize.grid_resizes_per_gesture.mean" in metrics else ""))
    elif workload in ("agents", "idle"):
        out.append(f"  visible panes {config.get('panes')}; hidden models {config.get('hidden')}; measured {config.get('duration')} s after {config.get('warmup')} s warm-up; cursor blink {config.get('blink')}")
        rows, previous = [], None
        for sample in samples:
            if phase_of(sample) in ("blank", "done"):
                continue
            rows.append(_footprint_row(sample, roles, None, previous))
            previous = sample
        out.append("\nFootprint by phase (MiB):")
        out.append(table(headers, rows))
        start, end = by_phase.get("measure-start"), by_phase.get("measure-end")
        pairs = [("measured window", interval(start, end))] if start and end else []
        out.append("\nCPU% (of one core) and energy over the measured window:")
        out.append(_interval_table(pairs, roles))
        metrics = compute_metrics(report)
        for key in ("window.power_mw.total", "window.wakeups_per_s.total", "driver.renders_per_s", "driver.kib_per_s", "driver.timer_lag_mean_ms", "renderer.visible_frames_per_s", "renderer.gpu_submissions_per_s", "renderer.panes_per_submission", "renderer.animation_frames_per_s", "renderer.idle_animation_frames_per_s", "renderer.timer_wakeups_per_s", "renderer.work_done_waits_per_s", "renderer.page_wakeups_per_s", "renderer.stalled_frame_requests_per_s", "renderer.workdone_latency_mean_ms", "renderer.frame_latency_focused_mean_ms", "renderer.frame_latency_background_mean_ms", "renderer.render_callback_ms_per_s"):
            if key in metrics:
                out.append(f"  {key}: {metrics[key]:.2f}")
    else:
        rows, previous = [], None
        for sample in samples:
            rows.append(_footprint_row(sample, roles, None, previous))
            previous = sample
        out.append(table(headers, rows))
    qualification = report.get("qualification") or {}
    for advisory in qualification.get("advisories") or []:
        out.append(f"\nADVISORY: {advisory}")
    if qualification.get("failures"):
        out.append("\nQUALIFICATION FAILURES (results are not valid evidence):")
        for failure in qualification["failures"][:12]:
            out.append(f"  - {failure['phase']}: {'; '.join(failure['reasons'])}")
        if len(qualification["failures"]) > 12:
            out.append(f"  ... {len(qualification['failures']) - 12} more")
    for warning in (report.get("warnings") or [])[:8]:
        out.append(f"  warning: {warning}")
    out.append(f"\n  host {report.get('environment', {}).get('chip', '?')}; load average at start {report.get('environment', {}).get('loadAverageStart')}; end {report.get('environment', {}).get('loadAverageEnd')}")
    out.append(f"  scope: {report.get('scope')}")
    return "\n".join(out)


# ---------------------------------------------------------------------------------------------
# Comparison
# ---------------------------------------------------------------------------------------------

def _fmt(value: float | None) -> str:
    if value is None:
        return "-"
    return f"{value:,.2f}" if abs(value) < 100000 else f"{value:,.0f}"


def median_metrics(reports: list[dict]) -> dict[str, float]:
    """Per-metric median across repeated runs (a single report returns its own metrics)."""
    per_report = [compute_metrics(report) for report in reports]
    names = [name for name in per_report[0] if all(name in other for other in per_report)]
    result = {}
    for name in names:
        values = sorted(m[name] for m in per_report)
        mid = len(values) // 2
        result[name] = values[mid] if len(values) % 2 else (values[mid - 1] + values[mid]) / 2
    return result


def compare(baseline: dict | list[dict], candidate: dict | list[dict]) -> str:
    baselines = baseline if isinstance(baseline, list) else [baseline]
    candidates = candidate if isinstance(candidate, list) else [candidate]
    baseline, candidate = baselines[0], candidates[0]
    base_metrics, candidate_metrics = median_metrics(baselines), median_metrics(candidates)
    names = list(base_metrics) + [name for name in candidate_metrics if name not in base_metrics]
    out = [f"== comparison: {workload_of(baseline)} (baseline {str(baseline.get('sourceRevision'))[:10]} x{len(baselines)} -> candidate {str(candidate.get('sourceRevision'))[:10]} x{len(candidates)}; medians when repeated) =="]
    if workload_of(baseline) != workload_of(candidate):
        out.append("  warning: workloads differ; matching metric names only")
    for key in ("panes", "hidden", "cycles", "occlusionMode", "duration", "blink"):
        a, b = (baseline.get("config") or {}).get(key), (candidate.get("config") or {}).get(key)
        if a != b:
            out.append(f"  warning: config {key} differs ({a} vs {b})")
    for name, group in (("baseline", baselines), ("candidate", candidates)):
        failed = sum(1 for report in group if not (report.get("qualification") or {}).get("qualified", True))
        if failed:
            out.append(f"  warning: {failed} of {len(group)} {name} reports failed qualification")
    rows = []
    for name in names:
        a, b = base_metrics.get(name), candidate_metrics.get(name)
        if a is None and b is None:
            continue
        delta = None if a is None or b is None else b - a
        percent = "" if delta is None or a == 0 or a is None else f"{100 * delta / abs(a):+.1f}%"
        rows.append([name, _fmt(a), _fmt(b), "-" if delta is None else f"{delta:+,.2f}", percent])
    out.append(table(["metric", "baseline", "candidate", "delta", "%"], rows))
    return "\n".join(out)


def load(path: Path) -> dict:
    report = json.loads(Path(path).read_text())
    if isinstance(report.get("humanSummary"), list):
        report["humanSummary"] = "\n".join(report["humanSummary"])
    return report


def dump(report: dict) -> str:
    """Readable but compact JSON: summaries and metrics pretty-printed, raw samples one per line."""
    parts = []
    for key, value in report.items():
        if key in ("samples", "series", "nativeEvents") and isinstance(value, list):
            body = ",\n".join("  " + json.dumps(item, separators=(",", ":")) for item in value)
            parts.append(f" {json.dumps(key)}: [\n{body}\n ]")
            continue
        if key == "humanSummary" and isinstance(value, str):
            value = value.splitlines()
        parts.append(f" {json.dumps(key)}: " + json.dumps(value, indent=1).replace("\n", "\n "))
    return "{\n" + ",\n".join(parts) + "\n}\n"


def finite(value) -> bool:
    return isinstance(value, (int, float)) and math.isfinite(value)
