use super::*;
use serde_json::{json, Value};
use std::{
    io::{ErrorKind, Read, Write},
    os::unix::{io::AsRawFd, process::CommandExt},
    process::{Child, Command, Stdio},
};

struct Probe {
    child: Child,
    full: bool,
    deadline: Instant,
    pending: Vec<u8>,
    remaining: usize,
}

impl Drop for Probe {
    fn drop(&mut self) {
        if self.full {
            return super::super::super::codex::process::stop(&mut self.child);
        }
        // The unreaped leader owns this private process group.
        unsafe {
            libc::kill(-(self.child.id() as i32), libc::SIGKILL);
        }
        let _ = self.child.wait();
    }
}

impl Probe {
    fn open(cmd: &mut Command) -> Result<Self, String> {
        let child = cmd
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| FAILED)?;
        let probe = Self {
            child,
            full: super::super::super::full::supervised(cmd),
            deadline: Instant::now() + Duration::from_secs(8),
            pending: vec![],
            remaining: 512 * 1024,
        };
        for fd in [
            probe.child.stdin.as_ref().unwrap().as_raw_fd(),
            probe.child.stdout.as_ref().unwrap().as_raw_fd(),
        ] {
            unsafe {
                let flags = libc::fcntl(fd, libc::F_GETFL);
                if flags < 0 || libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) < 0 {
                    return Err(FAILED.into());
                }
            }
        }
        Ok(probe)
    }

    fn send(&mut self, v: Value) -> Result<(), String> {
        let mut line = v.to_string();
        line.push('\n');
        if line.len() > 4096 {
            return Err(FAILED.into());
        }
        self.child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(line.as_bytes())
            .map_err(|_| FAILED.into())
    }

    fn receive(&mut self, matches: impl Fn(&Value) -> bool) -> Result<Value, String> {
        let mut buf = [0; 8192];
        while Instant::now() < self.deadline {
            if let Some(end) = self.pending.iter().position(|b| *b == b'\n') {
                let row: Value =
                    serde_json::from_slice(&self.pending[..end]).map_err(|_| FAILED)?;
                self.pending.drain(..=end);
                if matches(&row) {
                    return Ok(row);
                }
                continue;
            }
            if self.pending.len() > 128 * 1024 {
                break;
            }
            match self.child.stdout.as_mut().unwrap().read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    self.remaining = self.remaining.checked_sub(n).ok_or(FAILED)?;
                    self.pending.extend_from_slice(&buf[..n]);
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10))
                }
                Err(_) => break,
            }
        }
        Err(FAILED.into())
    }
}

fn append(rows: &mut Vec<ChatModel>, values: &Value, key: &str) -> Result<(), String> {
    for row in values.as_array().ok_or(FAILED)?.iter().take(100) {
        let Some(id) = row[key].as_str().filter(|s| safe(s)) else {
            continue;
        };
        if row["hidden"] == true || rows.iter().any(|m| m.id == id) {
            continue;
        }
        // A provider description can contain arbitrary account-specific text.
        let label = row["displayName"]
            .as_str()
            .filter(|s| {
                !s.is_empty()
                    && s.len() <= 80
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b" ._-()[]".contains(&b))
            })
            .unwrap_or(id);
        let (efforts, default_effort) = super::super::super::effort::model(row, key == "model");
        rows.push(ChatModel {
            probe: false,
            efforts,
            default_effort,
            images: ImageSupport::advertised(row),
            default_model: row["isDefault"] == true,
            id: id.to_owned(),
            label: label.to_owned(),
        });
        if rows.len() >= 100 {
            break;
        }
    }
    Ok(())
}

pub(in super::super) fn codex(mut cmd: Command) -> Result<Vec<ChatModel>, String> {
    cmd.arg("app-server");
    if !super::super::super::full::supervised(&cmd) {
        cmd.arg("--stdio");
    }
    let mut p = Probe::open(&mut cmd)?;
    p.send(json!({"id":1,"method":"initialize","params":{
        "clientInfo":{"name":"tyller","version":env!("CARGO_PKG_VERSION")},
        "capabilities":{"experimentalApi":false}
    }}))?;
    let init = p.receive(|v| v["id"] == 1)?;
    if !p.full
        && init["result"]["userAgent"]
            .as_str()
            .and_then(|s| s.split_whitespace().next())
            != Some("tyller/0.180.0")
    {
        return Err(FAILED.into());
    }
    p.send(json!({"method":"initialized","params":{}}))?;
    let mut params = json!({"includeHidden":false,"limit":100});
    let mut rows = vec![];
    for id in 2..=5 {
        p.send(json!({"id":id,"method":"model/list","params":params}))?;
        let frame = p.receive(|v| v["id"] == id)?;
        let result = &frame["result"];
        append(&mut rows, &result["data"], "model")?;
        let Some(cursor) = result["nextCursor"].as_str() else {
            break;
        };
        if rows.len() >= 100 || cursor.len() > 512 {
            break;
        }
        params["cursor"] = json!(cursor);
    }
    Ok(rows)
}

pub(in super::super) fn claude(cmd: Command) -> Result<Vec<ChatModel>, String> {
    stream_models(cmd, claude::process::FLAGS, "list_models")
}
pub(in super::super) fn openclaude(cmd: Command) -> Result<Vec<ChatModel>, String> {
    stream_models(cmd, claude::process::OPEN_FLAGS, "initialize")
}
fn stream_models(
    mut cmd: Command,
    flags: &[&str],
    subtype: &str,
) -> Result<Vec<ChatModel>, String> {
    if super::super::super::full::supervised(&cmd) {
        cmd.args([
            "-p",
            "--verbose",
            "--output-format",
            "stream-json",
            "--input-format",
            "stream-json",
            "--no-session-persistence",
            "--dangerously-skip-permissions",
        ]);
    } else {
        cmd.args(&flags[..flags.len() - 2])
            .arg(r#"{"mcpServers":{}}"#)
            .args(["--input-format", "stream-json"]);
    }
    let mut p = Probe::open(&mut cmd)?;
    p.send(json!({"type":"control_request","request_id":"models","request":{"subtype":subtype}}))?;
    let frame =
        p.receive(|v| v["type"] == "control_response" && v["response"]["request_id"] == "models")?;
    let result = &frame["response"];
    if result["subtype"] != "success" {
        return Err(FAILED.into());
    }
    let mut rows = vec![];
    append(&mut rows, &result["response"]["models"], "value")?;
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_duplicate_invalid_and_personal_labels_are_excluded() {
        let mut rows = vec![];
        append(
            &mut rows,
            &json!([
                {"model":"a", "hidden":true}, {"model":"--override"},
                {"model":"a/b"}, {"model":"unsafe\n"}, {"model":"ok", "displayName":"<private>"},
                {"model":"ok"}
            ]),
            "model",
        )
        .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].label, "ok");
    }

    #[test]
    fn codex_pages_and_claude_control_without_a_prompt() {
        let dir = tempfile::tempdir().unwrap();
        let command = |source: &str| {
            let mut cmd = Command::new("/usr/bin/python3");
            cmd.env_clear()
                .current_dir(dir.path())
                .args(["-I", "-c", source]);
            cmd
        };
        let rows = codex(command(r#"
import json,sys
assert sys.argv[1:]==["app-server","--stdio"]
assert json.loads(input())["method"]=="initialize"
print(json.dumps(dict(id=1,result=dict(userAgent="tyller/0.180.0"))),flush=True)
assert json.loads(input())["method"]=="initialized"
for i in [2,3]:
    r=json.loads(input())
    assert r["method"]=="model/list"
    if i==3: assert r["params"]["cursor"]=="next"
    print(json.dumps(dict(id=i,result=dict(data=[dict(model="model"+str(i),hidden=False,supportedReasoningEfforts=[dict(reasoningEffort="high")],defaultReasoningEffort="high")],nextCursor="next" if i==2 else None))),flush=True)
"#)).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].default_effort.as_deref(), Some("high"));
        let rows = claude(command(r#"
import json,sys
assert "--input-format" in sys.argv and "--allowedTools" not in sys.argv
assert sys.argv[sys.argv.index("--tools")+1]==""
r=json.loads(input())
assert r["type"]=="control_request" and r["request"]["subtype"]=="list_models"
print(json.dumps(dict(type="control_response",response=dict(subtype="success",request_id=r["request_id"],response=dict(models=[dict(value="small",displayName="Small",supportsEffort=True,supportedEffortLevels=["low","high","ultracode","--bad"])])))),flush=True)
"#)).unwrap();
        assert_eq!(rows[0].label, "Small");
        assert_eq!(rows[0].efforts, ["low", "high"]);
    }

    #[test]
    #[ignore = "explicit local verified-CLI discovery only"]
    fn live_catalog_counts() {
        for entry in entries().filter(|e| e.profile.is_some()) {
            let result = if !(entry.available)() {
                "unverified or unavailable".to_owned()
            } else {
                launch::discover(entry.id)
                    .map(|rows| format!("{} models", rows.len()))
                    .unwrap_or_else(|_| "default only".into())
            };
            eprintln!("{} discovery {}", entry.label, result);
        }
    }
}
