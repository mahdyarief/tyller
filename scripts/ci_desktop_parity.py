"""Instrument the disposable CI checkout to exercise the real native window."""
import os
from pathlib import Path
import subprocess
import sys
import time

if os.environ.get("GITHUB_ACTIONS") != "true":
    sys.exit("Requires an ephemeral Actions checkout")

def inject(path, marker, text):
    file = Path(path)
    src = file.read_text(encoding="utf-8")
    assert marker in src
    file.write_text(src.replace(marker, marker + text, 1), encoding="utf-8")

inject("src-tauri/src/app_run.rs", ".setup(move |_app| {", """
            tauri::Listener::listen(_app, "desktop-smoke", |event| {
                let path = std::env::var("TYLLER_SMOKE_RESULT").unwrap();
                std::fs::write(path, event.payload()).unwrap();
            });
""")
inject("dist/index.html", "<head>", '<script src="/desktop-smoke.js"></script>')
Path("dist/desktop-smoke.js").write_text("""
const original = HTMLCanvasElement.prototype.getContext;
Object.defineProperty(navigator, "gpu", { value: undefined });
HTMLCanvasElement.prototype.getContext = function(kind, ...args) {
  return kind === "webgl2" ? null : original.call(this, kind, ...args);
};
const draws = new Set();
const draw = CanvasRenderingContext2D.prototype.fillText;
CanvasRenderingContext2D.prototype.fillText = function(text, ...args) {
  if (text.trim() && this.canvas.isConnected) draws.add(this.canvas);
  return draw.call(this, text, ...args);
};
let tries = 0;
const timer = setInterval(async () => {
  const pill = document.querySelector('[aria-label^="Remote access "]');
  const panes = [...draws].filter(c => c.isConnected && c.clientWidth > 100);
  const pass = pill?.textContent.trim().startsWith("Remote") && panes.length > 0;
  if (!pass && ++tries < 90) return;
  clearInterval(timer);
  await window.__TAURI_INTERNALS__.invoke("plugin:event|emit", {
    event: "desktop-smoke",
    payload: { pass: !!pass, drawn: panes.length, remote: pill?.textContent.trim(), ua: navigator.userAgent }
  });
}, 500);
""", encoding="utf-8")
subprocess.run(["cargo", "build", "--locked", "--features", "native-vt,tauri/custom-protocol",
                "-p", "tyller", "--bin", "tyller"], cwd="src-tauri", check=True)
import json
result = Path("smoke-result.json").resolve()
os.environ["TYLLER_SMOKE_RESULT"] = str(result)
binary = "tyller.exe" if os.name == "nt" else "tyller"
proc = subprocess.Popen([str(Path("src-tauri/target/debug", binary).resolve())])
try:
    for _ in range(75):
        time.sleep(1)
        if result.exists() and result.stat().st_size:
            data = json.loads(result.read_text())
            print(data)
            assert data["pass"]
            break
        if proc.poll() is not None:
            sys.exit(f"App exited: {proc.returncode}")
    else:
        sys.exit("No native WebView result")
finally:
    proc.terminate()
