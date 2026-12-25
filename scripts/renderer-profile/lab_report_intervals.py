"""Sample accessors and CPU/energy interval aggregation for renderer lab reports."""

from procstats import ROLE_LABEL, ROLE_ORDER

MIB = 1048576.0


# ---------------------------------------------------------------------------------------------
# Sample accessors
# ---------------------------------------------------------------------------------------------

def phase_of(sample: dict) -> str:
    return sample.get("phase") or sample["event"]["phase"]


def usable(report: dict) -> dict:
    """Drop bookkeeping samples (e.g. the final 'done' event) that carry no measurements."""
    return {**report, "samples": [s for s in report["samples"] if "footprint" in s]}


def workload_of(report: dict) -> str:
    return (report.get("config") or {}).get("workload", "default")


def total_bytes(sample: dict) -> int:
    return sample.get("footprintTotal", sample["footprint"]["total footprint"])


def footprint_by_role(sample: dict) -> dict[str, int]:
    if "footprintByRole" in sample:
        return sample["footprintByRole"]
    # Legacy samples: roles come from the footprint process names.
    names = {
        "renderer-lab": "host",
        "com.apple.WebKit.WebContent": "web_content",
        "com.apple.WebKit.GPU": "gpu",
        "com.apple.WebKit.Networking": "networking",
    }
    result: dict[str, int] = {}
    for process in sample["footprint"]["processes"]:
        role = names.get(process["name"], process["name"])
        result[role] = result.get(role, 0) + process["footprint"]
    return result


def graphics_mib(sample: dict, role: str) -> float | None:
    """Graphics memory a process owns without mapping it (IOSurface/canvas backing), from vmmap."""
    summary = (sample.get("vmmap") or {}).get(role)
    row = ((summary or {}).get("regions") or {}).get("owned unmapped (graphics)")
    if row is None:
        return None
    # Pages compressed or swapped out still count toward physical footprint, so a process whose
    # graphics memory is mostly compressed would look small by resident size alone.
    return max(row["resident"], row["dirty"] + row["swapped"]) / MIB


def pool_of(event: dict) -> dict:
    """WebGPU canvas pool counters of a page event (empty for renderers that predate them)."""
    return ((event.get("gpu") or {}).get("canvases")) or {}

def roles_present(samples: list[dict]) -> list[str]:
    seen = {role for sample in samples for role in footprint_by_role(sample)}
    ordered = [role for role in ROLE_ORDER if role in seen]
    return ordered + sorted(seen - set(ordered))


def label(role: str) -> str:
    return ROLE_LABEL.get(role, role)


def sample_by_phase(report: dict) -> dict[str, dict]:
    return {phase_of(sample): sample for sample in report["samples"]}


def slope(xs: list[float], ys: list[float]) -> float | None:
    if len(xs) < 2:
        return None
    mean_x = sum(xs) / len(xs)
    mean_y = sum(ys) / len(ys)
    denominator = sum((x - mean_x) ** 2 for x in xs)
    if denominator == 0:
        return None
    return sum((x - mean_x) * (y - mean_y) for x, y in zip(xs, ys)) / denominator


# ---------------------------------------------------------------------------------------------
# Intervals: CPU and energy between two samples
# ---------------------------------------------------------------------------------------------

def _counters(sample: dict, edge: str) -> tuple[dict, int, int | None]:
    """Counters at the start of sampling ('pre') or when sampling finished ('post')."""
    if edge == "post" and sample.get("rusagePost"):
        return sample["rusagePost"], sample["tMonoNsPost"], sample.get("windowServerCpuNsPost")
    return sample.get("rusage") or {}, sample["tMonoNs"], sample.get("windowServerCpuNs")


def interval(start: dict, end: dict) -> dict | None:
    """Resource use between the end of `start`'s sampling and the beginning of `end`'s.

    Returns None for samples without rusage (reports from the older lab).
    """
    before, t0, ws0 = _counters(start, "post")
    after, t1, ws1 = _counters(end, "pre")
    if not before or not after or t1 <= t0:
        return None
    seconds = (t1 - t0) / 1e9
    roles = {}
    complete = True
    for pid, role in (end.get("roles") or {}).items():
        a, b = before.get(pid), after.get(pid)
        if not a or not b or a.get("start_abstime") != b.get("start_abstime"):
            complete = False
            continue
        entry = roles.setdefault(role, {"cpu_ns": 0, "pcpu_ns": 0, "energy_nj": 0, "energy_known": True, "wakeups": 0, "instructions": 0, "cycles": 0})
        entry["cpu_ns"] += b["cpu_ns"] - a["cpu_ns"]
        entry["pcpu_ns"] += b.get("pcpu_ns", 0) - a.get("pcpu_ns", 0)
        entry["wakeups"] += (b["interrupt_wakeups"] - a["interrupt_wakeups"]) + (b["idle_wakeups"] - a["idle_wakeups"])
        entry["instructions"] += b["instructions"] - a["instructions"]
        entry["cycles"] += b["cycles"] - a["cycles"]
        if a["energy_nj"] is None or b["energy_nj"] is None:
            entry["energy_known"] = False
        else:
            entry["energy_nj"] += b["energy_nj"] - a["energy_nj"]
    result = {
        "seconds": seconds,
        "complete": complete,
        "cpu_pct": {role: 100.0 * v["cpu_ns"] / (seconds * 1e9) for role, v in roles.items()},
        "energy_j": {role: v["energy_nj"] / 1e9 for role, v in roles.items() if v["energy_known"]},
        "wakeups_per_s": {role: v["wakeups"] / seconds for role, v in roles.items()},
        "cpu_ns": {role: v["cpu_ns"] for role, v in roles.items()},
        "pcpu_ns": sum(v["pcpu_ns"] for v in roles.values()),
        "instructions": sum(v["instructions"] for v in roles.values()),
        "cycles": sum(v["cycles"] for v in roles.values()),
    }
    result["cpu_pct_total"] = sum(result["cpu_pct"].values())
    result["energy_j_total"] = sum(result["energy_j"].values()) if result["energy_j"] else None
    result["energy_j_per_min"] = {role: v / seconds * 60 for role, v in result["energy_j"].items()}
    result["energy_j_per_min_total"] = (
        result["energy_j_total"] / seconds * 60 if result["energy_j_total"] is not None else None
    )
    result["power_mw_total"] = (
        result["energy_j_total"] / seconds * 1000 if result["energy_j_total"] is not None else None
    )
    result["wakeups_per_s_total"] = sum(result["wakeups_per_s"].values())
    if ws0 is not None and ws1 is not None:
        result["window_server_cpu_pct"] = 100.0 * (ws1 - ws0) / (seconds * 1e9)
    return result


def aggregate(intervals: list[dict]) -> dict | None:
    """Time-weighted combination of several intervals (e.g. every hidden hold of a run)."""
    intervals = [i for i in intervals if i]
    if not intervals:
        return None
    seconds = sum(i["seconds"] for i in intervals)
    roles = {role for i in intervals for role in i["cpu_ns"]}
    cpu_ns = {role: sum(i["cpu_ns"].get(role, 0) for i in intervals) for role in roles}
    energy = {role: sum(i["energy_j"].get(role, 0) for i in intervals) for role in {r for i in intervals for r in i["energy_j"]}}
    result = {
        "seconds": seconds,
        "complete": all(i["complete"] for i in intervals),
        "pcpu_ns": sum(i.get("pcpu_ns", 0) for i in intervals),
        "instructions": sum(i.get("instructions", 0) for i in intervals),
        "cycles": sum(i.get("cycles", 0) for i in intervals),
        "cpu_ns": cpu_ns,
        "cpu_pct": {role: 100.0 * v / (seconds * 1e9) for role, v in cpu_ns.items()},
        "energy_j": energy,
        "energy_j_per_min": {role: v / seconds * 60 for role, v in energy.items()},
        "wakeups_per_s": {},
    }
    result["cpu_pct_total"] = sum(result["cpu_pct"].values())
    result["energy_j_total"] = sum(energy.values()) if energy else None
    result["energy_j_per_min_total"] = result["energy_j_total"] / seconds * 60 if energy else None
    result["power_mw_total"] = result["energy_j_total"] / seconds * 1000 if energy else None
    ws = [i for i in intervals if "window_server_cpu_pct" in i]
    if ws:
        result["window_server_cpu_pct"] = sum(i["window_server_cpu_pct"] * i["seconds"] for i in ws) / sum(i["seconds"] for i in ws)
    return result
