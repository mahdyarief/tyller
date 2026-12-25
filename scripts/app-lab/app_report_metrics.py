"""Metric computation for app-lab reports."""

import statistics

from lab_report import MIB, interval, slope

from app_report_compact import (
    KEY_CATEGORIES,
    ROLES,
    SHORT,
    categories_of,
    category_dirty,
    category_reclaimable,
    diag_of,
    phase_of,
    role_mib,
    roles_in,
    sample_by_phase,
    scenario_of,
    total_mib,
    usable,
    vmmap_graphics,
)

# ---------------------------------------------------------------------------------------------
# Metrics
# ---------------------------------------------------------------------------------------------


def round_metrics(metrics: dict) -> dict:
    return {name: round(value, 4) if isinstance(value, float) else value for name, value in metrics.items()}


def _footprint_metrics(metrics: dict, name: str, sample: dict) -> None:
    metrics[f"footprint.{name}.total_mib"] = total_mib(sample)
    for role, value in sample["footprintByRole"].items():
        metrics[f"footprint.{name}.{role}_mib"] = value / MIB
    for role in ("web_content", "gpu", "host"):
        cats = categories_of(sample, role)
        for category in KEY_CATEGORIES[:3] + ["JS VM Gigacage", "untagged (VM_ALLOCATE)", "IOAccelerator (graphics)"]:
            entry = cats.get(category)
            if entry and (entry.get("dirty") or entry.get("reclaimable")):
                metrics[f"cat.{name}.{role}.{SHORT[category]}_mib"] = entry.get("dirty", 0.0)
                if entry.get("reclaimable"):
                    metrics[f"cat.{name}.{role}.{SHORT[category]}_reclaimable_mib"] = entry["reclaimable"]
        graphics = vmmap_graphics(sample, role)
        if graphics is not None:
            metrics[f"vmmap.{name}.{role}.owned_unmapped_gfx_mib"] = graphics


def _interval_metrics(metrics: dict, prefix: str, value: dict | None) -> None:
    if not value:
        return
    metrics[f"{prefix}.seconds"] = value["seconds"]
    for role, pct in sorted(value["cpu_pct"].items()):
        metrics[f"{prefix}.cpu_pct.{role}"] = pct
    metrics[f"{prefix}.cpu_pct.total"] = value["cpu_pct_total"]
    app_only = sum(pct for role, pct in value["cpu_pct"].items() if role != "workload")
    metrics[f"{prefix}.cpu_pct.app_total"] = app_only
    if value.get("window_server_cpu_pct") is not None:
        metrics[f"{prefix}.cpu_pct.window_server"] = value["window_server_cpu_pct"]
    for role, joules in sorted(value["energy_j_per_min"].items()):
        metrics[f"{prefix}.energy_j_per_min.{role}"] = joules
    if value.get("energy_j_per_min_total") is not None:
        metrics[f"{prefix}.energy_j_per_min.total"] = value["energy_j_per_min_total"]
        metrics[f"{prefix}.power_mw.total"] = value["power_mw_total"]
    for role, wakeups in sorted(value["wakeups_per_s"].items()):
        metrics[f"{prefix}.wakeups_per_s.{role}"] = wakeups
    metrics[f"{prefix}.wakeups_per_s.total"] = value["wakeups_per_s_total"]
    if value.get("instructions"):
        metrics[f"{prefix}.instructions_g_per_s"] = value["instructions"] / value["seconds"] / 1e9
        metrics[f"{prefix}.cycles_g_per_s"] = value["cycles"] / value["seconds"] / 1e9


def _series_metrics(metrics: dict, name: str, samples: list[tuple[int, dict]], base: dict | None) -> None:
    """Growth of the total, the per-role footprint and the key categories over cycles."""
    if not samples:
        return
    xs = [c for c, _ in samples]
    totals = [total_mib(s) for _, s in samples]
    metrics[f"{name}.max_mib"] = max(totals)
    metrics[f"{name}.mean_mib"] = statistics.fmean(totals)
    fit = slope(xs, totals)
    if fit is not None:
        metrics[f"{name}.growth_mib_per_cycle"] = fit
    if base:
        metrics[f"{name}.growth_first_to_last_mib"] = totals[-1] - total_mib(base)
        for role in roles_in([base] + [s for _, s in samples]):
            metrics[f"{name}.growth.{role}_mib"] = role_mib(samples[-1][1], role) - role_mib(base, role)
        for role in ("web_content", "gpu", "host"):
            for category in ("WebKit malloc", "IOSurface", "untagged (VM_ALLOCATE)", "IOAccelerator (graphics)"):
                last = category_dirty(samples[-1][1], role, category) - category_dirty(base, role, category)
                if abs(last) >= 0.05:
                    metrics[f"{name}.growth.{role}.{SHORT[category]}_mib"] = last
            last = category_reclaimable(samples[-1][1], role, "IOSurface") - category_reclaimable(base, role, "IOSurface")
            if abs(last) >= 0.05:
                metrics[f"{name}.growth.{role}.iosurf_reclaimable_mib"] = last
    for role in roles_in([s for _, s in samples]):
        fit = slope(xs, [role_mib(s, role) for _, s in samples])
        if fit is not None:
            metrics[f"{name}.growth_mib_per_cycle.{role}"] = fit
    for role in ("web_content", "gpu", "host"):
        for category in ("WebKit malloc", "IOSurface", "untagged (VM_ALLOCATE)"):
            fit = slope(xs, [category_dirty(s, role, category) for _, s in samples])
            if fit is not None and abs(fit) >= 0.005:
                metrics[f"{name}.growth_mib_per_cycle.{role}.{SHORT[category]}"] = fit
        fit = slope(xs, [category_reclaimable(s, role, "IOSurface") for _, s in samples])
        if fit is not None and abs(fit) >= 0.005:
            metrics[f"{name}.growth_mib_per_cycle.{role}.iosurf_reclaimable"] = fit


def _event_samples(report: dict, step: str) -> list[tuple[int, dict]]:
    found = [(s["event"]["cycle"], s) for s in report["samples"] if s["event"].get("step") == step and "cycle" in s["event"]]
    return sorted(found, key=lambda pair: pair[0])


def _series_by_role(report: dict) -> list[tuple[float, dict[str, float]]]:
    """[(wall time, role -> phys_footprint MiB)] from the cheap timeline."""
    result = []
    for entry in report.get("series") or []:
        roles: dict[str, float] = {}
        for value in entry["processes"].values():
            if value["role"] in ROLES:
                roles[value["role"]] = roles.get(value["role"], 0.0) + value["phys_footprint"] / MIB
        if roles:
            roles["total"] = sum(v for k, v in roles.items() if k != "total")
            result.append((entry["tWall"], roles))
    return result


def timeline_windows(report: dict) -> list[tuple[int, float, float]]:
    """(cycle, start, end) wall-clock windows, one per switch/cycle/drag, from the page events."""
    scenario = scenario_of(report)
    windows = []
    previous = None
    for sample in report["samples"]:
        event = sample["event"]
        end = sample["tWall"] if "tWall" in sample else event.get("tWall", 0) / 1000
        if "cycle" in event and event.get("cycle", 0) > 0 and (
            scenario != "occlusion" or event.get("step") == "visible"
        ):
            start = event.get("switchedAt", None)
            start = start / 1000 if start else (previous if previous is not None else end - 5)
            windows.append((event["cycle"], start, end))
        previous = end
    return windows


def _timeline_metrics(metrics: dict, report: dict) -> None:
    series = _series_by_role(report)
    windows = timeline_windows(report)
    if not series or not windows:
        return
    for role in ("total", "web_content", "gpu", "host"):
        floors, peaks, lasts = [], [], []
        for cycle, start, end in windows:
            values = [roles[role] for t, roles in series if start <= t <= end and role in roles]
            if values:
                floors.append((cycle, min(values)))
                peaks.append((cycle, max(values)))
                lasts.append((cycle, values[-1]))
        if len(floors) >= 2:
            for name, group in (("floor", floors), ("peak", peaks), ("last", lasts)):
                fit = slope([c for c, _ in group], [v for _, v in group])
                if fit is not None:
                    metrics[f"timeline.{name}_growth_mib_per_cycle.{role}"] = fit
                metrics[f"timeline.{name}.first.{role}_mib"] = group[0][1]
                metrics[f"timeline.{name}.last.{role}_mib"] = group[-1][1]
                metrics[f"timeline.{name}.max.{role}_mib"] = max(v for _, v in group)
    values = [roles["total"] for _, roles in series]
    metrics["timeline.total.max_mib"] = max(values)
    metrics["timeline.total.min_mib"] = min(values)
    metrics["timeline.samples"] = len(series)


def _counter_metrics(metrics: dict, by_phase: dict, samples: list[dict]) -> None:
    """Per-cycle rates of the optional WebGPU/DOM lifecycle counters (--instrument)."""
    base = by_phase.get("baseline")
    cycles = [s for s in samples if "cycle" in s["event"] and s["event"]["cycle"] > 0]
    if not base or not cycles:
        return
    first = diag_of(base).get("counters")
    last = diag_of(cycles[-1]).get("counters")
    count = cycles[-1]["event"]["cycle"]
    if not first or not last or not count:
        return
    for key, value in last.items():
        if key == "instrumented" or not isinstance(value, (int, float)):
            continue
        delta = value - first.get(key, 0)
        metrics[f"counters.{key}_per_cycle"] = delta / count
    # IPC: report the busiest commands by calls per cycle.
    ipc = {k: v for k, v in last.items() if k.startswith("ipc.") and k != "ipc.bytes"}
    for key in sorted(ipc, key=lambda k: -(ipc[k] - first.get(k, 0)))[:12]:
        metrics[f"ipc.{key[4:]}_per_cycle"] = (ipc[key] - first.get(key, 0)) / count
    for kind in {k.rsplit(".", 1)[0] for k in last if k.endswith(".created")}:
        created, finalized = last.get(f"{kind}.created", 0), last.get(f"{kind}.finalized", 0)
        metrics[f"counters.{kind}.alive"] = created - finalized


SMOOTH_FIELDS = [
    ("fps", "fps", None),
    ("frameIntervalMs", "frame_interval_p95_ms", "p95"),
    ("busyIntervalMs", "busy_interval_p50_ms", "p50"),
    ("busyIntervalMs", "busy_interval_p95_ms", "p95"),
    ("busyIntervalMs", "busy_interval_max_ms", "max"),
    ("rafIntervalMs", "raf_interval_p95_ms", "p95"),
    ("refreshMs", "refresh_ms", None),
    ("frameCostMs", "frame_cost_p95_ms", "p95"),
    ("frameCostMs", "frame_cost_max_ms", "max"),
    ("contentAgeMs", "content_age_p50_ms", "p50"),
    ("contentAgeMs", "content_age_p95_ms", "p95"),
    ("contentAgeMs", "content_age_max_ms", "max"),
    ("reflowIntervalMs", "reflow_interval_p50_ms", "p50"),
    ("reflowIntervalMs", "reflow_interval_p95_ms", "p95"),
    ("reflowIntervalMs", "reflow_interval_max_ms", "max"),
    ("rectLagMs", "rect_lag_p95_ms", "p95"),
    ("rectLagMs", "rect_lag_max_ms", "max"),
    ("gridStalenessMs", "staleness_p50_ms", "p50"),
    ("gridStalenessMs", "staleness_p95_ms", "p95"),
    ("gridStalenessMs", "staleness_max_ms", "max"),
    ("staleShare", "stale_share", None),
    ("gridResizesPerS", "grid_resizes_per_s", None),
    ("settleMs", "settle_ms", None),
    ("gridResizesMaxPane", "sigwinch_per_pane_max", None),
    ("cursorClipped", "cursor_clipped_frames", None),
    ("cursorFrames", "cursor_frames", None),
    ("resizeCostMs", "resize_cost_p95_ms", "p95"),
    ("frozenMs", "frozen_ms", None),
    ("frozenMaxMs", "frozen_max_ms", None),
    ("frozenOverFrame", "frozen_over_frame", None),
    ("frozenShare", "frozen_share", None),
    ("blankFrames", "blank_frames", None),
    ("erasedPrompts", "erased_prompts", None),
    ("redrawMs", "redraw_p50_ms", "p50"),
    ("redrawMs", "redraw_p95_ms", "p95"),
    ("slowFrames", "slow_frames", None),
    ("stalledFrames", "stalled_frames", None),
    ("frames", "frames", None),
]


def _smooth_metrics(metrics: dict, steps: list[dict]) -> None:
    """Per-gesture smoothness (page-side probe), reduced over the gestures: median and worst."""
    smooths = [s["event"]["smooth"] for s in steps if isinstance((s.get("event") or {}).get("smooth"), dict)]
    if not smooths:
        return
    metrics["smooth.gestures"] = len(smooths)
    for field, name, sub in SMOOTH_FIELDS:
        values = []
        for smooth in smooths:
            value = smooth.get(field)
            if sub is not None and isinstance(value, dict):
                value = value.get(sub)
            if isinstance(value, (int, float)):
                values.append(float(value))
        if values:
            metrics[f"smooth.{name}.median"] = statistics.median(values)
            metrics[f"smooth.{name}.worst"] = max(values) if name not in ("fps", "frames") else min(values)
    reallocs = [r for smooth in smooths for r in smooth.get("reallocs") or []]
    metrics["smooth.reallocs"] = len(reallocs)
    if reallocs:
        metrics["smooth.realloc_cost_max_ms"] = max(r["costMs"] for r in reallocs)


def compute_metrics(report: dict) -> dict[str, float]:
    full = report
    report = usable(report)
    scenario = scenario_of(report)
    samples = report["samples"]
    by_phase = sample_by_phase(report)
    metrics: dict[str, float] = {}
    for sample in samples:
        phase = phase_of(sample)
        if phase in ("setup", "baseline", "cycles-complete", "end+10s", "end+30s", "post-gc+2s", "post-gc+10s", "resize-settled", "measure-start", "measure-end", "setup-complete"):
            _footprint_metrics(metrics, phase, sample)
    last_event = samples[-1]["event"] if samples else {}
    diag = last_event.get("diag") or {}
    pool = (diag.get("ghosttyWebGpu") or {}).get("canvases") or {}
    for key in ("created", "reused", "reconfigured", "destroyed", "idle", "leased", "parked", "backingStoreResizes", "windowFrames"):
        if key in pool and isinstance(pool[key], (int, float)):
            metrics[f"pool.{key}"] = pool[key]
    mirror = (diag.get("ghosttyWebGpu") or {}).get("gcMirror") or {}
    for key in ("frames", "allocations", "allocatedBytes"):
        if key in mirror:
            metrics[f"gc_mirror.{key}"] = mirror[key]
    metrics["dom.max_canvases"] = max((diag_of(s).get("dom") or {}).get("canvases", 0) for s in samples)
    core = diag.get("ghosttyCore") or {}
    if core:
        metrics["wasm.instances"] = core.get("wasmInstanceCount", 0)
        metrics["wasm.memory_mib"] = core.get("wasmMemoryBytes", 0) / MIB
    metrics["wasm.max_memory_mib"] = max(((diag_of(s).get("ghosttyCore") or {}).get("wasmMemoryBytes", 0) / MIB for s in samples), default=0)
    metrics["dom.elements"] = (diag.get("dom") or {}).get("elements", 0)
    _timeline_metrics(metrics, full)
    _counter_metrics(metrics, by_phase, samples)

    if scenario in ("tabs", "occlusion", "resize", "split-drag"):
        base = by_phase.get("baseline")
        if scenario == "tabs":
            switches = sorted(
                ((s["event"]["cycle"], s) for s in samples if phase_of(s).startswith("switch-")),
                key=lambda pair: pair[0],
            )
            _series_metrics(metrics, "tabs.switch", switches, base)
            # Tab roles: odd switches land on the agent tab, even ones on the shell tab.
            order = (by_phase.get("setup", {}).get("event") or {}).get("order") or []
            if order and len(order) <= 2:
                for parity, label in ((1, "agent"), (0, "shell")):
                    group = [(c, s) for c, s in switches if c % 2 == parity]
                    if group:
                        metrics[f"tabs.on_{label}.mean_mib"] = statistics.fmean(total_mib(s) for _, s in group)
            visible = switches
        elif scenario == "occlusion":
            visible = _event_samples(report, "visible")
            hidden = _event_samples(report, "hidden")
            _series_metrics(metrics, "occlusion.visible", visible, base)
            if hidden:
                totals = [total_mib(s) for _, s in hidden]
                metrics["occlusion.hidden.max_mib"] = max(totals)
                metrics["occlusion.hidden.mean_mib"] = statistics.fmean(totals)
            per = {}
            for cycle, s in hidden:
                hide = s["event"].get("hide") or {}
                per[cycle] = bool(hide.get("ok") and hide.get("occluded"))
            metrics["cycles.occluded"] = sum(per.values())
        else:
            steps = [s for s in samples if phase_of(s).split("-")[0] in ("shrink", "grow", "drag")]
            visible = [(i + 1, s) for i, s in enumerate(steps)]
            _series_metrics(metrics, "resize.drags", visible, base)
            for sample in steps:
                metrics[f"footprint.{phase_of(sample)}.total_mib"] = total_mib(sample)
            if steps:
                metrics["resize.peak_total_mib"] = max(total_mib(s) for s in steps)
                metrics["resize.peak_web_content_mib"] = max(role_mib(s, "web_content") for s in steps)
                metrics["resize.peak_over_baseline_mib"] = metrics["resize.peak_total_mib"] - (total_mib(base) if base else 0)
            window = [(by_phase.get("baseline"), steps[-1])] if base and steps else []
            for start, end in window:
                _interval_metrics(metrics, "resize.drag", interval(start, end))
            _smooth_metrics(metrics, steps)
        if "end+30s" in by_phase and "post-gc+10s" in by_phase:
            metrics["footprint.gc_recovered_mib"] = total_mib(by_phase["end+30s"]) - total_mib(by_phase["post-gc+10s"])
            metrics["footprint.gc_recovered.web_content_mib"] = role_mib(by_phase["end+30s"], "web_content") - role_mib(by_phase["post-gc+10s"], "web_content")
            metrics["footprint.gc_recovered.web_content.malloc_mib"] = category_dirty(by_phase["end+30s"], "web_content", "WebKit malloc") - category_dirty(by_phase["post-gc+10s"], "web_content", "WebKit malloc")
        if base and "end+30s" in by_phase:
            metrics["footprint.settle_delta_vs_baseline_mib"] = total_mib(by_phase["end+30s"]) - total_mib(base)
            for role in roles_in(samples):
                metrics[f"footprint.settle_delta.{role}_mib"] = role_mib(by_phase["end+30s"], role) - role_mib(base, role)
        if base and visible:
            metrics["footprint.max_after_baseline_mib"] = max(total_mib(s) for _, s in visible) - total_mib(base)
        # CPU/energy over the loop and over the idle tail.
        if base and visible:
            _interval_metrics(metrics, "loop", interval(base, visible[-1][1]))
        if "cycles-complete" in by_phase and "end+30s" in by_phase:
            _interval_metrics(metrics, "tail", interval(by_phase["cycles-complete"], by_phase["end+30s"]))
        return metrics

    # agents-steady / idle
    start, end = by_phase.get("measure-start"), by_phase.get("measure-end")
    if not start or not end:
        return metrics
    metrics["footprint.delta_mib"] = total_mib(end) - total_mib(start)
    window = interval(start, end)
    _interval_metrics(metrics, "window", window)
    seconds = window["seconds"] if window else (end["tMonoNs"] - start["tMonoNs"]) / 1e9
    counters_a, counters_b = diag_of(start).get("counters"), diag_of(end).get("counters")
    if counters_a and counters_b and seconds:
        for key, value in counters_b.items():
            if key != "instrumented" and isinstance(value, (int, float)) and value - counters_a.get(key, 0):
                metrics[f"counters.{key}_per_s"] = (value - counters_a.get(key, 0)) / seconds
    metrics["page.css_animations"] = diag_of(end).get("animations") or 0
    gpu_a, gpu_b = diag_of(start).get("ghosttyWebGpu") or {}, diag_of(end).get("ghosttyWebGpu") or {}
    if gpu_a and gpu_b:
        metrics["renderer.gpu_submissions_per_s"] = (gpu_b["submittedFrames"] - gpu_a["submittedFrames"]) / seconds
        for key, name in (("animationFrames", "animation_frames"), ("idleAnimationFrames", "idle_animation_frames"), ("timerWakeups", "timer_wakeups"), ("workDoneWaits", "work_done_waits")):
            if key in gpu_a and key in gpu_b:
                metrics[f"renderer.{name}_per_s"] = (gpu_b[key] - gpu_a[key]) / seconds
    transport_a, transport_b = diag_of(start).get("ptyTransport") or {}, diag_of(end).get("ptyTransport") or {}
    hub_a, hub_b = transport_a.get("hub") or {}, transport_b.get("hub") or {}
    for key in ("polls", "bytes", "frames"):
        if isinstance(hub_a.get(key), (int, float)) and isinstance(hub_b.get(key), (int, float)):
            metrics[f"pty.hub_{key}_per_s"] = (hub_b[key] - hub_a[key]) / seconds
    return metrics
