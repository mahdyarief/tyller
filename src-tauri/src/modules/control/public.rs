use super::*;
use crate::modules::agent_state::AgentService;
use crate::modules::workspace_state::{public_context, worker_host::public_agent, ControlContext};
use tyller_control_protocol::public::{validate, OPS};
use tyller_state::settings_store::SettingsStore;

/// A public error carries a detail only after these codes: the current task, the
/// agents that are turned on, what to do with an attached file, how to read in
/// pages, the models there are, who has a name, what a brief or a report lacks,
/// and what a worker does instead of starting workers.
const DETAILED: [&str; 16] = [
    "candidate_required",
    "stale_context",
    "unknown_agent",
    "not_found",
    "list_too_large",
    "model_not_allowed",
    "name_in_use",
    "incomplete_brief",
    "incomplete_report",
    "worker_only",
    "level_limit",
    "already_reported",
    "not_your_part",
    "close_only",
    "no_coordinator",
    "parts_open",
];

fn detailed(error: &str) -> Option<(&str, &str)> {
    error
        .split_once(':')
        .filter(|(code, _)| DETAILED.contains(code))
}

/// Only these codes reach an agent; anything else may describe the host.
fn public_code(error: &str) -> &str {
    if let Some((code, _)) = detailed(error) {
        return code;
    }
    match error {
        "stale_context"
        | "unsupported"
        | "not_found"
        | "ambiguous_name"
        | "unknown_role"
        | "queue_full"
        | "rate_limited"
        | "request_conflict"
        | "unknown_agent"
        | "unsupported_command"
        | "model_unsupported"
        | "model_not_allowed"
        | "provider_mismatch"
        | "invalid_params"
        | "task_closed"
        | "worker_running"
        | "too_large" => error,
        _ => "permission_denied",
    }
}

fn public_message(error: &str) -> &str {
    detailed(error)
        .map(|(_, detail)| detail)
        .filter(|detail| !detail.is_empty())
        .unwrap_or("Public operation rejected")
}

fn scope(
    app: &tauri::AppHandle,
    request: &ControlRequest,
    credential: Option<u32>,
) -> Option<(ControlContext, String, u32)> {
    let pane = request.caller.pane_id?;
    let target = TauriAgentHost(app).pane(pane, Some(credential?))?;
    let scope = public_context(app, pane).ok()?;
    (target.owner.as_ref() == scope.0.window_id).then_some(scope)
}

pub(super) fn operations(
    app: &tauri::AppHandle,
    request: &ControlRequest,
    credential: Option<u32>,
) -> Vec<String> {
    if scope(app, request, credential).is_none() {
        return vec![];
    }
    let mut ops: Vec<_> = OPS.iter().map(|s| s.to_string()).collect();
    if let (Some(pane), Some(pty)) = (request.caller.pane_id, credential) {
        if let Ok(Value::Array(extra)) = public_agent(app, pane, pty, "", &Value::Null) {
            ops.extend(extra.iter().filter_map(|v| v.as_str().map(str::to_owned)));
        }
    }
    ops
}

fn scoped_file(root: &Path, path: &Path) -> Option<PathBuf> {
    if !root.is_absolute() || !path.is_absolute() {
        return None;
    }
    let root = dunce::canonicalize(root).ok()?;
    let file = dunce::canonicalize(path).ok()?;
    (file.starts_with(root) && file.is_file()).then_some(file)
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Call {
    op: String,
    args: Value,
}

pub(super) fn dispatch(
    mut request: ControlRequest,
    app: &tauri::AppHandle,
    state: &ControlState,
    credential: Option<u32>,
) -> ControlResponse {
    let id = request.id.clone();
    let fail = |code: &str| ControlResponse::failure(id.clone(), code, "Public operation rejected");
    let Some((context, root, epoch)) = scope(app, &request, credential) else {
        return fail("no_context");
    };
    let Ok(Call { op, args }) = serde_json::from_value(request.params.take()) else {
        return fail("invalid_params");
    };
    let mut args = match validate(&op, args) {
        Ok(args) => args,
        Err(code) => return fail(code.split(':').next().unwrap_or("invalid_params")),
    };
    if !OPS.contains(&op.as_str()) {
        let (Some(pane), Some(pty)) = (request.caller.pane_id, credential) else {
            return fail("no_context");
        };
        return match public_agent(app, pane, pty, &op, &args) {
            Ok(result) => ControlResponse::success(id, result),
            Err(e) => {
                let code = public_code(&e);
                let message = public_message(&e);
                ControlResponse::failure(id, code, message)
            }
        };
    }
    if op == "get_context" {
        return ControlResponse::success(
            id,
            json!({"spaceId":context.space_id,"host":"local","paneId":request.caller.pane_id,"tabId":context.tab_id}),
        );
    }
    if matches!(
        op.as_str(),
        "show_diff" | "open_file" | "show_preview" | "get_diagnostics"
    ) {
        let Some(path) = args["path"]
            .as_str()
            .and_then(|p| scoped_file(Path::new(&root), Path::new(p)))
        else {
            return fail("path_not_accessible");
        };
        if !app
            .state::<workspace::WorkspaceRegistry>()
            .is_authorized(&path)
        {
            return fail("path_not_accessible");
        }
        if op == "show_diff" {
            let registry = app.state::<workspace::WorkspaceRegistry>();
            let staged = args["staged"] == true;
            match diff_target(&registry, &root, &path, staged) {
                Ok(target) => args["target"] = target,
                Err(code) => return fail(code),
            }
        }
        args["path"] = json!(fs::to_canon(path));
    }
    request.params = args;
    let Some((now, current, latest)) = scope(app, &request, credential) else {
        return fail("no_context");
    };
    if current != root
        || latest != epoch
        || now.space_id != context.space_id
        || now.tab_id != context.tab_id
        || now.window_id != context.window_id
    {
        return fail("stale_context");
    }
    let listing = op == "list_terminals";
    request.method = op;
    let mut response = forward_in_context(request, app, state, FRONTEND_TIMEOUT, context);
    if let Some(rows) = response.result.as_mut().filter(|_| listing) {
        let ptys = app.state::<crate::modules::pty::PtyState>();
        app.state::<AgentService>()
            .describe_terminals(rows, |pty| ptys.session_handle(pty)?.link.last_output());
        // The short name, as in agent_list: a custom agent's id says nothing.
        app.state::<SettingsStore>().read_settings(|settings| {
            for row in rows.as_array_mut().into_iter().flatten() {
                if let Some(name) = row["agent"]["name"]
                    .as_str()
                    .map(|id| settings.agent_name(id))
                {
                    row["agent"]["name"] = name.into();
                }
            }
        });
    }
    response
}

fn diff_target(
    registry: &workspace::WorkspaceRegistry,
    root: &str,
    path: &Path,
    staged: bool,
) -> Result<Value, &'static str> {
    use crate::modules::git::operations;
    let env = workspace::WorkspaceEnv::Local;
    let dir = path
        .parent()
        .and_then(Path::to_str)
        .ok_or("path_not_accessible")?;
    let repo = operations::resolve_repo(registry, dir, &env)
        .map_err(|_| "repo_unavailable")?
        .ok_or("not_a_repository")?;
    let base = dunce::canonicalize(&repo.repo_root).map_err(|_| "repo_unavailable")?;
    if !base.starts_with(dunce::canonicalize(root).map_err(|_| "path_not_accessible")?) {
        return Err("path_not_accessible");
    }
    let status =
        operations::status(registry, &repo.repo_root, &env).map_err(|_| "status_unavailable")?;
    let file = status
        .changed_files
        .iter()
        .find(|f| base.join(&f.path) == path)
        .ok_or("no_changes")?;
    if staged && !file.staged || !staged && !(file.unstaged || file.untracked) {
        return Err("no_changes");
    }
    Ok(
        json!({"path":file.path,"originalPath":file.original_path,"repoRoot":repo.repo_root, "mode":if staged {"+"}else{"-"}}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_too_large_result_is_named_and_unknown_failures_are_not() {
        assert_eq!(public_code("too_large"), "too_large");
        assert_eq!(public_code("cannot open /home/me/x"), "permission_denied");
    }

    #[test]
    fn contract_codes_reach_the_agent_and_other_errors_stay_private() {
        assert_eq!(public_code("stale_context:{\"task\":3}"), "stale_context");
        assert_eq!(public_message("stale_context:{\"task\":3}"), "{\"task\":3}");
        assert_eq!(public_message("stale_context"), "Public operation rejected");
        assert_eq!(
            public_code("unknown_agent:Agents turned on: claude."),
            "unknown_agent"
        );
        assert_eq!(
            public_message("unknown_agent:Agents turned on: claude."),
            "Agents turned on: claude."
        );
        assert_eq!(public_code("not_found:Save it."), "not_found");
        for code in [
            "incomplete_brief",
            "incomplete_report",
            "worker_only",
            "candidate_required",
        ] {
            let told = format!("{code}:{{\"missing\":[\"files\"]}}");
            assert_eq!(public_code(&told), code);
            assert_eq!(public_message(&told), "{\"missing\":[\"files\"]}");
        }
        assert_eq!(public_message("not_found:Save it."), "Save it.");
        assert_eq!(public_message("not_found"), "Public operation rejected");
        for code in [
            "unknown_agent",
            "unsupported_command",
            "model_unsupported",
            "model_not_allowed",
            "provider_mismatch",
            "invalid_params",
        ] {
            assert_eq!(public_code(code), code);
        }
        for private in [
            "Cannot open team settings",
            "unsupported_command: /opt/x --key",
            "",
        ] {
            assert_eq!(public_code(private), "permission_denied");
        }
    }
    #[test]
    fn file_is_scoped_to_origin_even_for_matching_names() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        for root in [&a, &b] {
            std::fs::write(root.path().join("same"), "").unwrap();
        }
        assert!(scoped_file(a.path(), &a.path().join("same")).is_some());
        assert!(scoped_file(a.path(), &b.path().join("same")).is_none());
        assert!(scoped_file(a.path(), Path::new("same")).is_none());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(b.path(), a.path().join("link")).unwrap();
            assert!(scoped_file(a.path(), &a.path().join("link/same")).is_none());
        }
    }
}

#[cfg(test)]
mod git_tests {
    use super::*;
    use crate::modules::git::{operations, testutil::TestRepo};

    #[test]
    fn review_staged_and_working_tree_without_mutations() {
        let r = TestRepo::new();
        r.write("original", "base\n");
        r.commit_all("base");
        r.git(&["mv", "original", "renamed"]);
        r.write("renamed", "edited\n");
        r.write_bytes("new.bin", &[0, 1, 2]);
        let before = r.git(&["status", "--porcelain"]);
        let index = r.git(&["write-tree"]);
        let inspect =
            |file: &str, staged| diff_target(&r.registry, &r.path(), &r.root.join(file), staged);
        let staged = inspect("renamed", true).unwrap();
        assert_eq!(staged["originalPath"], "original");
        assert_eq!(staged["mode"], "+");
        assert_eq!(inspect("renamed", false).unwrap()["mode"], "-");
        assert!(inspect("new.bin", false).is_ok());
        assert_eq!(inspect("new.bin", true), Err("no_changes"));
        let diff = operations::diff(&r.registry, &r.path(), Some("renamed"), false, &r.ws).unwrap();
        assert_eq!(
            diff.diff_text.trim(),
            r.git(&["diff", "--", "renamed"]).trim()
        );
        assert_eq!(before, r.git(&["status", "--porcelain"]));
        assert_eq!(index, r.git(&["write-tree"]));
        assert_eq!(r.read("renamed"), "edited\n");
    }
}
