"""Compaction, qualification and sample accessors for app-lab reports."""

import re
import subprocess

from lab_report import MIB

SCENARIOS = ["tabs", "resize", "split-drag", "occlusion", "agents-steady", "idle", "fs-churn", "input"]
ROLES = ["host", "web_content", "gpu", "networking"]
ROLE_LABELS = {"host": "host", "web_content": "WebContent", "gpu": "GPU", "networking": "Network", "workload": "PTY-procs", "web_content_prewarmed": "WC-prewarm"}
# Footprint categories worth a column; everything else is rolled into the process total.
KEY_CATEGORIES = [
    "WebKit malloc",
    "IOSurface",
    "Owned physical footprint (unmapped) (graphics)",
    "IOAccelerator",
    "IOAccelerator (graphics)",
    "CoreAnimation",
    "JS VM Gigacage",
    "JS JIT generated code",
    "untagged (VM_ALLOCATE)",
    "MALLOC_SMALL",
    "MALLOC_LARGE",
    "MALLOC_TINY",
    "Accelerate image backing stores",
]
SHORT = {
    "WebKit malloc": "malloc",
    "IOSurface": "iosurf",
    "Owned physical footprint (unmapped) (graphics)": "gfx-unmapped",
    "IOAccelerator": "ioaccel",
    "IOAccelerator (graphics)": "ioaccel-gfx",
    "CoreAnimation": "coreanim",
    "JS VM Gigacage": "gigacage",
    "JS JIT generated code": "jit",
    "untagged (VM_ALLOCATE)": "vm_alloc",
    "MALLOC_SMALL": "m_small",
    "MALLOC_LARGE": "m_large",
    "MALLOC_TINY": "m_tiny",
    "Accelerate image backing stores": "accel-img",
}


# ---------------------------------------------------------------------------------------------
# Compaction of raw tool output (kept small: reports are committed as evidence)
# ---------------------------------------------------------------------------------------------


def _category_row(entry: dict) -> list[int]:
    return [entry.get(key, 0) for key in ("dirty", "swapped", "clean", "reclaimable", "wired", "regions")]


def _nonzero_categories(categories: dict) -> dict[str, list[int]]:
    result = {}
    for name, entry in (categories or {}).items():
        row = _category_row(entry)
        if any(row[:5]):
            result[name] = row
    return result


def compact_footprint(raw: dict, members: dict[int, str]) -> dict:
    """footprint -j, reduced to non-zero categories. Rows are [dirty, swapped, clean, reclaimable, wired, regions]."""
    processes = []
    by_role: dict[str, int] = {}
    for process in raw["processes"]:
        role = members.get(process["pid"], process["name"])
        by_role[role] = by_role.get(role, 0) + process["footprint"]
        processes.append({
            "pid": process["pid"], "role": role, "name": process["name"], "footprint": process["footprint"],
            "peak": (process.get("auxiliary") or {}).get("phys_footprint_peak"),
            "categories": _nonzero_categories(process.get("categories")),
        })
    shared = []
    for group in raw.get("shared") or []:
        categories = _nonzero_categories(group.get("categories"))
        if categories:
            shared.append({"pids": group.get("pids"), "specific": group.get("specific_to_pid"), "categories": categories})
    return {"total": raw["total footprint"], "byRole": by_role, "processes": processes, "shared": shared}


RUSAGE_KEYS = ("start_abstime", "cpu_ns", "pcpu_ns", "energy_nj", "interrupt_wakeups", "idle_wakeups", "instructions", "cycles", "phys_footprint")


def compact_rusage(value: dict | None) -> dict | None:
    """The rusage fields CPU/energy intervals need (the rest of the V6 struct is noise in a report)."""
    if not value:
        return value
    return {key: value[key] for key in RUSAGE_KEYS if key in value}


def compact_vmmap(summary: dict | None) -> dict | None:
    if not summary:
        return None
    regions = {name: row for name, row in (summary.get("regions") or {}).items() if row["virtual"] >= (1 << 20) or row["resident"] or row["swapped"]}
    return {"physicalFootprint": summary.get("physicalFootprint"), "regions": regions}


_VMMAP_V_ROW = re.compile(r"^(?P<name>\S.*?)\s+(?P<start>[0-9a-f]{6,})-(?P<end>[0-9a-f]{6,})\s+\[\s*(?P<vsize>[\d.]+[KMGT]?)\s+(?P<resident>[\d.]+[KMGT]?)\s+(?P<dirty>[\d.]+[KMGT]?)\s+(?P<swapped>[\d.]+[KMGT]?)\](?P<rest>.*)$")
_UNITS = {"": 1, "K": 1 << 10, "M": 1 << 20, "G": 1 << 30, "T": 1 << 40}


def _size(text: str) -> int:
    return round(float(text[:-1] if text[-1] in _UNITS else text) * _UNITS.get(text[-1] if text[-1] in _UNITS else "", 1))


def vmmap_iosurfaces(pid: int) -> dict | None:
    """IOSurface regions of a process from `vmmap -v`: count, bytes by state, size histogram."""
    try:
        result = subprocess.run(["vmmap", "-v", str(pid)], capture_output=True, text=True, timeout=60)
    except subprocess.TimeoutExpired:
        return None
    if result.returncode != 0:
        return None
    regions = []
    for line in result.stdout.splitlines():
        match = _VMMAP_V_ROW.match(line)
        if match and match["name"].strip() == "IOSurface":
            regions.append({
                "bytes": int(match["end"], 16) - int(match["start"], 16),
                "resident": _size(match["resident"]), "dirty": _size(match["dirty"]), "swapped": _size(match["swapped"]),
                "volatile": "PURGE=V" in match["rest"] or "purgeable" in match["rest"].lower(),
                "rest": match["rest"].strip()[:60],
            })
    histogram: dict[str, int] = {}
    for region in regions:
        key = f"{region['bytes'] / MIB:.2f}M"
        histogram[key] = histogram.get(key, 0) + 1
    return {
        "count": len(regions),
        "bytes": sum(r["bytes"] for r in regions),
        "resident": sum(r["resident"] for r in regions),
        "dirty": sum(r["dirty"] for r in regions),
        "volatile": sum(r["bytes"] for r in regions if r["volatile"]),
        "histogram": histogram,
        "sample": regions[:3],
    }


def _prune(value, depth: int):
    """Numbers, booleans and short strings of a diagnostics object, `depth` levels deep."""
    if isinstance(value, dict):
        if depth <= 0:
            return None
        out = {k: _prune(v, depth - 1) for k, v in value.items()}
        return {k: v for k, v in out.items() if v is not None}
    if isinstance(value, list):
        return [_prune(v, depth - 1) for v in value[:64]] if depth > 0 else None
    if isinstance(value, str):
        return value[:80]
    return value


def slim_event(event: dict) -> dict:
    """The page event without the per-session diagnostics detail (kept: counts and sizes)."""
    slim = dict(event)
    diag = dict(slim.get("diag") or {})
    sessions = []
    for session in diag.get("ghosttySessions") or []:
        sessions.append({
            "leafId": session.get("leafId"), "pty": session.get("pty"), "visible": session.get("visible"), "focused": session.get("focused"),
            "model": _prune(session.get("model"), 2), "surface": _prune(session.get("surface"), 2),
        })
    diag["ghosttySessions"] = sessions
    slim["diag"] = diag
    return slim


# ---------------------------------------------------------------------------------------------
# Qualification
# ---------------------------------------------------------------------------------------------


def qualify(scenario: str, phase: str, event: dict) -> list[str]:
    """Reasons this sample is not valid evidence for the phase it claims to measure."""
    if phase in ("blank", "setup", "done", "error"):
        return []
    native = event.get("native") or {}
    diag = event.get("diag") or {}
    reasons = []
    if scenario == "occlusion" and event.get("step") == "hidden":
        hide = event.get("hide") or {}
        if not hide.get("ok") or not hide.get("occluded"):
            reasons.append(f"window was not occluded by '{hide.get('mode')}'")
        if native.get("occlusionVisible"):
            reasons.append("AppKit still reports the window visible during the hold")
        if diag.get("visibility") != "hidden":
            reasons.append(f"document.visibilityState={diag.get('visibility')} during the hold")
        return reasons
    # `unfocused` scenarios move another application to the front on purpose (a window that stays
    # visible but is not key, like an app left behind another one); occlusion still disqualifies.
    unfocused = bool(event.get("unfocused"))
    if not native.get("appActive") and not unfocused:
        reasons.append("application is not active")
    if not native.get("key") and not unfocused:
        reasons.append("benchmark window is not key")
    if not native.get("occlusionVisible"):
        reasons.append("window is occluded")
    if diag.get("visibility") != "visible":
        reasons.append(f"document.visibilityState={diag.get('visibility')}")
    gpu = diag.get("ghosttyWebGpu") or {}
    if gpu and not gpu.get("windowFocused") and not unfocused:
        reasons.append("renderer reports the window unfocused")
    show = event.get("show")
    if show is not None and not show.get("ok"):
        reasons.append("window did not return to visible+key after show")
    return reasons


# ---------------------------------------------------------------------------------------------
# Sample accessors
# ---------------------------------------------------------------------------------------------


def usable(report: dict) -> dict:
    return {**report, "samples": [s for s in report["samples"] if "footprint" in s]}


def phase_of(sample: dict) -> str:
    return sample.get("phase") or sample["event"]["phase"]


def sample_by_phase(report: dict) -> dict[str, dict]:
    return {phase_of(s): s for s in report["samples"]}


def scenario_of(report: dict) -> str:
    return (report.get("config") or {}).get("scenario", "tabs")


def total_mib(sample: dict) -> float:
    return sample["footprintTotal"] / MIB


def role_mib(sample: dict, role: str) -> float:
    return sample["footprintByRole"].get(role, 0) / MIB


def categories_of(sample: dict, role: str) -> dict[str, dict[str, float]]:
    """Category -> {dirty, swapped, clean, reclaimable, wired, shared_*} in MiB for a role.

    `own` rows come from the process; rows from shared groups where the process is named in
    `specific_to_pid` are added (memory only that process holds in a shared group); group-wide
    shared rows are reported under shared_* and not added.
    """
    fp = sample["footprint"]
    result: dict[str, dict[str, float]] = {}
    pid = next((p["pid"] for p in fp["processes"] if p["role"] == role), None)
    if pid is None:
        return result

    def add(name: str, row: list[int], prefix: str = "") -> None:
        entry = result.setdefault(name, {})
        for key, value in zip(("dirty", "swapped", "clean", "reclaimable", "wired"), row[:5]):
            entry[prefix + key] = entry.get(prefix + key, 0.0) + value / MIB

    for process in fp["processes"]:
        if process["pid"] == pid:
            for name, row in process["categories"].items():
                add(name, row)
    for group in fp["shared"]:
        if pid not in (group.get("pids") or []):
            continue
        if group.get("specific") == pid:
            for name, row in group["categories"].items():
                add(name, row)
        elif group.get("specific") is None:
            for name, row in group["categories"].items():
                add(name, row, "shared_")
    return result


def category_dirty(sample: dict, role: str, name: str) -> float:
    return categories_of(sample, role).get(name, {}).get("dirty", 0.0)


def category_reclaimable(sample: dict, role: str, name: str) -> float:
    return categories_of(sample, role).get(name, {}).get("reclaimable", 0.0)


def vmmap_graphics(sample: dict, role: str) -> float | None:
    region = (((sample.get("vmmap") or {}).get(role) or {}).get("regions") or {}).get("owned unmapped (graphics)")
    if region is None:
        return None
    return max(region["resident"], region["dirty"] + region["swapped"]) / MIB


def roles_in(samples: list[dict]) -> list[str]:
    seen = {role for s in samples for role in s["footprintByRole"]}
    return [r for r in ROLES if r in seen] + sorted(seen - set(ROLES))


def diag_of(sample: dict) -> dict:
    return (sample["event"].get("diag") or {})


def pool_of(sample: dict) -> dict:
    return ((diag_of(sample).get("ghosttyWebGpu") or {}).get("canvases")) or {}
