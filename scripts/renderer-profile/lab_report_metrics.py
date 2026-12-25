"""Metric computation for renderer lab reports."""

from lab_report_intervals import (
    MIB,
    aggregate,
    footprint_by_role,
    graphics_mib,
    interval,
    phase_of,
    pool_of,
    roles_present,
    sample_by_phase,
    slope,
    total_bytes,
    usable,
    workload_of,
)

def _pool_metrics(metrics: dict, event: dict) -> None:
    pool = pool_of(event)
    for key in ("created", "reused", "reconfigured", "destroyed"):
        if key in pool:
            metrics[f"pool.{key}"] = pool[key]
    surfaces = event.get("surfaces") or []
    if "backingStoreResizes" in pool:
        # One shared window canvas: the runtime counts the swapchain allocations.
        metrics["renderer.backing_store_resizes"] = pool["backingStoreResizes"]
    elif surfaces and "backingStoreResizes" in surfaces[0]:
        metrics["renderer.backing_store_resizes"] = sum(s.get("backingStoreResizes", 0) for s in surfaces)


def _surface_total(sample: dict | None, key: str) -> int | None:
    event = (sample or {}).get("event") or {}
    if key == "backingStoreResizes" and "backingStoreResizes" in pool_of(event):
        return pool_of(event)["backingStoreResizes"]
    surfaces = event.get("surfaces") or []
    if not surfaces or key not in surfaces[0]:
        return None
    return sum(s.get(key, 0) for s in surfaces)


def _resize_metrics(metrics: dict, by_phase: dict, named: list[dict]) -> None:
    """Per-drag counters and the peak WebContent / total footprint of the shrink-N and grow-N phases."""
    gestures = [s for s in named if phase_of(s).startswith(("shrink-", "grow-"))]
    if not gestures:
        return
    metrics["resize.gestures"] = len(gestures)
    metrics["resize.peak_total_mib"] = max(total_bytes(s) for s in gestures) / MIB
    metrics["resize.peak_web_content_mib"] = max(footprint_by_role(s).get("web_content", 0) for s in gestures) / MIB
    for key, name in (("backingStoreResizes", "backing_store_resizes"), ("gridResizes", "grid_resizes"), ("deferredGridResizes", "deferred_grid_resizes")):
        previous = _surface_total(by_phase.get("baseline"), key)
        counts = []
        for sample in gestures:
            current = _surface_total(sample, key)
            if previous is not None and current is not None:
                counts.append(current - previous)
            previous = current
        if counts:
            metrics[f"resize.{name}_per_gesture.max"] = max(counts)
            metrics[f"resize.{name}_per_gesture.mean"] = sum(counts) / len(counts)

# ---------------------------------------------------------------------------------------------
# Metrics (flat, comparable between reports)
# ---------------------------------------------------------------------------------------------

def _cycle_samples(report: dict, step: str) -> list[tuple[int, dict]]:
    found = []
    for sample in report["samples"]:
        event = sample["event"]
        if event.get("step") == step and "cycle" in event:
            found.append((event["cycle"], sample))
    return sorted(found, key=lambda pair: pair[0])


def _add_interval_metrics(metrics: dict, prefix: str, value: dict | None) -> None:
    if not value:
        return
    metrics[f"{prefix}.seconds"] = value["seconds"]
    for role, pct in sorted(value["cpu_pct"].items()):
        metrics[f"{prefix}.cpu_pct.{role}"] = pct
    metrics[f"{prefix}.cpu_pct.total"] = value["cpu_pct_total"]
    if value.get("window_server_cpu_pct") is not None:
        metrics[f"{prefix}.cpu_pct.window_server"] = value["window_server_cpu_pct"]
    for role, joules in sorted(value["energy_j_per_min"].items()):
        metrics[f"{prefix}.energy_j_per_min.{role}"] = joules
    if value.get("energy_j_per_min_total") is not None:
        metrics[f"{prefix}.energy_j_per_min.total"] = value["energy_j_per_min_total"]
        metrics[f"{prefix}.power_mw.total"] = value["power_mw_total"]
    if value.get("wakeups_per_s_total"):
        metrics[f"{prefix}.wakeups_per_s.total"] = value["wakeups_per_s_total"]
    total_cpu = sum(value["cpu_ns"].values())
    if total_cpu and value.get("pcpu_ns") is not None:
        metrics[f"{prefix}.p_core_share_pct"] = 100.0 * value["pcpu_ns"] / total_cpu
    if value.get("instructions"):
        # Work done, independent of core type and frequency: the stable CPU comparison metric.
        metrics[f"{prefix}.instructions_g_per_s"] = value["instructions"] / value["seconds"] / 1e9
        metrics[f"{prefix}.cycles_g_per_s"] = value["cycles"] / value["seconds"] / 1e9


def _footprint_metrics(metrics: dict, name: str, sample: dict) -> None:
    metrics[f"footprint.{name}.total_mib"] = total_bytes(sample) / MIB
    for role, value in footprint_by_role(sample).items():
        metrics[f"footprint.{name}.{role}_mib"] = value / MIB
    for role in ("web_content", "gpu"):
        value = graphics_mib(sample, role)
        if value is not None:
            metrics[f"graphics.{name}.{role}_mib"] = value


def compute_metrics(report: dict) -> dict[str, float]:
    report = usable(report)
    workload = workload_of(report)
    samples = report["samples"]
    by_phase = sample_by_phase(report)
    metrics: dict[str, float] = {}
    if workload == "default":
        for sample in samples:
            metrics[f"footprint.{phase_of(sample)}.total_mib"] = total_bytes(sample) / MIB
        if "repainted" in by_phase:
            _pool_metrics(metrics, by_phase["repainted"]["event"])
        return metrics

    if workload in ("occlusion", "canvas", "tabs"):
        hidden = _cycle_samples(report, "hidden")
        visible = _cycle_samples(report, "visible")
        base = by_phase.get("baseline")
        if base:
            _footprint_metrics(metrics, "baseline", base)
        if visible:
            _footprint_metrics(metrics, "cycle1_visible", visible[0][1])
            _footprint_metrics(metrics, "last_visible", visible[-1][1])
            totals = [total_bytes(s) / MIB for _, s in visible]
            metrics["footprint.max_visible_mib"] = max(totals)
            metrics["footprint.mean_visible_mib"] = sum(totals) / len(totals)
            fit = slope([c for c, _ in visible], totals)
            if fit is not None:
                metrics["footprint.growth_mib_per_cycle"] = fit
            if base:
                metrics["footprint.growth_total_mib"] = totals[-1] - total_bytes(base) / MIB
                for role in roles_present(samples):
                    first = footprint_by_role(base).get(role, 0)
                    last = footprint_by_role(visible[-1][1]).get(role, 0)
                    metrics[f"footprint.growth.{role}_mib"] = (last - first) / MIB
        if hidden:
            totals = [total_bytes(s) / MIB for _, s in hidden]
            metrics["footprint.max_hidden_mib"] = max(totals)
            metrics["footprint.mean_hidden_mib"] = sum(totals) / len(totals)
        for name in ("end+10s", "end+30s", "post-gc+2s", "post-gc+10s", "post-gc+30s"):
            if name in by_phase:
                _footprint_metrics(metrics, name, by_phase[name])
        if "baseline" in by_phase and "end+30s" in by_phase:
            metrics["footprint.settle_delta_vs_baseline_mib"] = (total_bytes(by_phase["end+30s"]) - total_bytes(by_phase["baseline"])) / MIB
        if "end+30s" in by_phase and "post-gc+30s" in by_phase:
            metrics["footprint.gc_recovered_mib"] = (total_bytes(by_phase["end+30s"]) - total_bytes(by_phase["post-gc+30s"])) / MIB
        elif "end+30s" in by_phase and "post-gc+10s" in by_phase:
            metrics["footprint.gc_recovered_mib"] = (total_bytes(by_phase["end+30s"]) - total_bytes(by_phase["post-gc+10s"])) / MIB
        last = samples[-1]["event"] if samples else {}
        canvases = last.get("canvases") or {}
        for key in ("canvasCreated", "canvasFinalized", "contextCreated", "contextFinalized", "configure", "unconfigure", "textureAcquired", "textureFinalized"):
            if key in canvases:
                metrics[f"js.{key}"] = canvases[key]
        metrics["js.domCanvases_max"] = max((s["event"].get("canvases") or {}).get("domCanvases", 0) for s in samples)
        presentation = last.get("presentation") or {}
        metrics["js.reclamations"] = presentation.get("reclamations", 0)
        metrics["js.presentation_transitions"] = presentation.get("transitions", 0)
        _pool_metrics(metrics, last)
        per_cycle = {}  # cycle -> (occluded, reclaimed); control runs carry these on the visible sample
        for _, s in hidden + visible:
            event = s["event"]
            if "hide" not in event and "reclaimedThisCycle" not in event:
                continue
            occluded, reclaimed = per_cycle.get(event["cycle"], (False, False))
            hide = event.get("hide") or {}
            per_cycle[event["cycle"]] = (
                occluded or bool(hide.get("occluded") and hide.get("ok")),
                reclaimed or event.get("reclaimedThisCycle", 0) > 0,
            )
        metrics["cycles.occluded"] = sum(1 for o, _ in per_cycle.values() if o)
        metrics["cycles.reclaimed"] = sum(1 for _, r in per_cycle.values() if r)
        # CPU/energy while hidden vs while visible, time-weighted over every cycle.
        hidden_intervals, visible_intervals = [], []
        previous = base
        for (_, h), (_, v) in zip(hidden, visible):
            if previous:
                hidden_intervals.append(interval(previous, h))
            visible_intervals.append(interval(h, v))
            previous = v
        if hidden:
            _add_interval_metrics(metrics, "hidden", aggregate(hidden_intervals))
            _add_interval_metrics(metrics, "visible", aggregate(visible_intervals))
        elif base and visible:  # control runs take no hidden sample: report the whole loop
            _add_interval_metrics(metrics, "cycles", interval(base, visible[-1][1]))
        return metrics

    if workload in ("move", "resize"):
        named = [s for s in samples if phase_of(s) not in ("blank", "done")]
        for sample in named:
            _footprint_metrics(metrics, phase_of(sample), sample)
        totals = [total_bytes(s) / MIB for s in named]
        metrics["footprint.max_mib"] = max(totals)
        if workload == "resize":
            _resize_metrics(metrics, by_phase, named)
        if "baseline" in by_phase and "settle+30s" in by_phase:
            metrics["footprint.growth_total_mib"] = (total_bytes(by_phase["settle+30s"]) - total_bytes(by_phase["baseline"])) / MIB
        last = samples[-1]["event"]
        canvases = last.get("canvases") or {}
        for key in ("canvasCreated", "canvasFinalized", "contextCreated", "contextFinalized", "configure", "unconfigure", "textureAcquired", "textureFinalized"):
            if key in canvases:
                metrics[f"js.{key}"] = canvases[key]
        metrics["js.reclamations"] = (last.get("presentation") or {}).get("reclamations", 0)
        _pool_metrics(metrics, last)
        for key, value in ((last.get("native") or {}).get("counters") or {}).items():
            metrics[f"native.{key}"] = value
        steps = [s for s in samples if phase_of(s).startswith("steps-") and phase_of(s) != "steps-settled"]
        jumps = [s for s in samples if phase_of(s).startswith("jumps-") and phase_of(s) != "jumps-settled"]
        if "baseline" in by_phase and steps:
            _add_interval_metrics(metrics, "steps", interval(by_phase["baseline"], steps[-1]))
        if "steps-settled" in by_phase and jumps:
            _add_interval_metrics(metrics, "jumps", interval(by_phase["steps-settled"], jumps[-1]))
        return metrics

    # agents / idle
    start, end = by_phase.get("measure-start"), by_phase.get("measure-end")
    if not start or not end:
        return metrics
    _footprint_metrics(metrics, "start", start)
    _footprint_metrics(metrics, "end", end)
    metrics["footprint.delta_mib"] = (total_bytes(end) - total_bytes(start)) / MIB
    window = interval(start, end)
    _add_interval_metrics(metrics, "window", window)
    if window:
        for role, value in sorted(window["wakeups_per_s"].items()):
            metrics[f"window.wakeups_per_s.{role}"] = value
    a, b = start["event"], end["event"]
    seconds = window["seconds"] if window else (end["tMonoNs"] - start["tMonoNs"]) / 1e9
    driver_a, driver_b = a.get("driver") or {}, b.get("driver") or {}
    renders = driver_b.get("renders", 0) - driver_a.get("renders", 0)
    if renders:
        metrics["driver.renders_per_s"] = renders / seconds
        metrics["driver.kib_per_s"] = (driver_b["bytes"] - driver_a["bytes"]) / 1024 / seconds
        metrics["driver.model_write_ms_per_s"] = (driver_b["writeMs"] - driver_a["writeMs"]) / seconds
        samples_lag = driver_b["lagSamples"] - driver_a["lagSamples"]
        if samples_lag:
            metrics["driver.timer_lag_mean_ms"] = (driver_b["lagSumMs"] - driver_a["lagSumMs"]) / samples_lag
        metrics["driver.timer_lag_max_ms"] = driver_b["lagMaxMs"]
    surfaces_a, surfaces_b = a.get("surfaces") or [], b.get("surfaces") or []
    visible_frames = sum(
        s2["frames"] - s1["frames"] for s1, s2 in zip(surfaces_a, surfaces_b) if s2.get("visible")
    )
    metrics["renderer.visible_frames_per_s"] = visible_frames / seconds
    metrics["renderer.uploaded_kib_per_s"] = sum(s2["uploadedBytes"] - s1["uploadedBytes"] for s1, s2 in zip(surfaces_a, surfaces_b)) / 1024 / seconds
    timing_a, timing_b = a.get("renderTiming") or [], b.get("renderTiming") or []
    metrics["renderer.render_callback_ms_per_s"] = sum(t2["milliseconds"] - t1["milliseconds"] for t1, t2 in zip(timing_a, timing_b)) / seconds
    gpu_a, gpu_b = a.get("gpu") or {}, b.get("gpu") or {}
    if gpu_a and gpu_b:
        metrics["renderer.gpu_submissions_per_s"] = (gpu_b["submittedFrames"] - gpu_a["submittedFrames"]) / seconds
        metrics["renderer.atlas_uploads"] = gpu_b["atlasUploads"] - gpu_a["atlasUploads"]
        # Wakeup accounting (renderers that predate these counters leave the metrics out).
        for key, name in (("animationFrames", "animation_frames"), ("idleAnimationFrames", "idle_animation_frames"), ("timerWakeups", "timer_wakeups"), ("workDoneWaits", "work_done_waits")):
            if key in gpu_a and key in gpu_b:
                metrics[f"renderer.{name}_per_s"] = (gpu_b[key] - gpu_a[key]) / seconds
        if "animationFrames" in gpu_a and "animationFrames" in gpu_b:
            metrics["renderer.page_wakeups_per_s"] = metrics["renderer.animation_frames_per_s"] + metrics["renderer.timer_wakeups_per_s"] + metrics["renderer.work_done_waits_per_s"]
        if "stalledFrameRequests" in gpu_a and "stalledFrameRequests" in gpu_b:
            metrics["renderer.stalled_frame_requests_per_s"] = (gpu_b["stalledFrameRequests"] - gpu_a["stalledFrameRequests"]) / seconds

        def mean_delta(path: tuple[str, ...], name: str) -> None:
            def pick(gpu: dict) -> dict | None:
                node = gpu
                for key in path:
                    node = (node or {}).get(key)
                return node

            before, after = pick(gpu_a), pick(gpu_b)
            if before and after and after["count"] > before["count"]:
                metrics[f"renderer.{name}_mean_ms"] = (after["sumMs"] - before["sumMs"]) / (after["count"] - before["count"])
                metrics[f"renderer.{name}_max_ms"] = after["maxMs"]

        mean_delta(("workDoneLatency",), "workdone_latency")
        mean_delta(("frameLatency", "focused"), "frame_latency_focused")
        mean_delta(("frameLatency", "background"), "frame_latency_background")
        submissions = gpu_b["submittedFrames"] - gpu_a["submittedFrames"]
        if submissions:
            metrics["renderer.panes_per_submission"] = visible_frames / submissions
    beats = b.get("heartbeats") or []
    metrics["qualification.heartbeats_unfocused"] = sum(1 for h in beats if not h.get("hasFocus") or h.get("visibility") != "visible")
    return metrics
