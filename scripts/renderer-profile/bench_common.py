"""System helpers shared by the renderer-profile and app-lab benchmark runners."""

import json
import plistlib
import subprocess
from pathlib import Path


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
