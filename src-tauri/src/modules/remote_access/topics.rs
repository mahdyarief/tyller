//! The topics a page follows: their frames, subscribing and the poll.

use super::*;

impl SolidAccess {
    pub(super) fn bell_panes(
        &self,
        scope: &AccessScope,
    ) -> Result<BTreeSet<(u32, u32)>, AccessError> {
        let mut scope = scope.clone();
        scope.space_ids = self
            .app
            .state::<WebRemoteState>()
            .devices()
            .granted_spaces(&scope.device_id, scope.grant_epoch)
            .ok_or_else(AccessError::grant_changed)?;
        let (_, entries, private) = self.workspace_service().remote_snapshot(&scope)?;
        self.check_device(&scope)?;
        Ok(entries
            .into_iter()
            .filter(|entry| !private.contains(&entry.tab.id))
            .flat_map(|entry| {
                entry
                    .tab
                    .panes
                    .into_iter()
                    .map(move |pane| (entry.tab.id, pane.leaf_id))
            })
            .collect())
    }

    fn scoped_topic_frame(
        &self,
        scope: &AccessScope,
        doc: &scoped::RemoteDocument,
        topic: &str,
    ) -> Result<serde_json::Value, AccessError> {
        match topic {
            super::super::agent_state::SUMMARY => {
                let panes = self.bell_panes(scope)?;
                let label = self.relay_label_of(scope)?;
                Ok(super::super::agent_state::browser_summary(
                    &self.app, &label, &panes,
                ))
            }
            "cli-decisions" => super::super::workspace_state::cli_decision::pending(
                &self.app,
                scope,
                &self.relay_label_of(scope)?,
            )
            .map(|rows| {
                self.app
                    .state::<super::super::agent_state::AgentService>()
                    .name_deciders(rows)
            }),
            super::super::control::page::TOPIC => {
                let client =
                    super::super::control::page::client(scope, self.relay_label_of(scope)?);
                Ok(self
                    .app
                    .state::<super::super::control::ControlState>()
                    .page_requests(&client))
            }
            "workspace" => self
                .workspace_service()
                .remote_workspace_view(
                    scope,
                    &self.app.state::<WebRemoteState>().devices(),
                    doc.selected_space.as_deref().or(doc.shown_space.as_deref()),
                    scoped::relay_label(&self.app, scope).ok().as_deref(),
                )
                .map(|mut view| {
                    if let Some(id) = &doc.taken {
                        view["taken"] = id.as_str().into();
                    }
                    view
                }),
            _ if scoped::GLOBAL_APP_TOPICS.contains(&topic) => Ok(self
                .app
                .state::<StateStream>()
                .topic_value(topic)
                .unwrap_or(serde_json::Value::Null)),
            _ if topic.starts_with("space:") => {
                let space_id = topic.strip_prefix("space:").unwrap_or_default();
                self.workspace_service().remote_page_view(
                    scope,
                    space_id,
                    doc.focused_tab,
                    &doc.shown_tabs,
                )
            }
            // Null, not an error: losing this grant must not stop the page.
            _ if topic.starts_with("workers:") || topic.starts_with("chat:") => {
                let space_id = topic
                    .strip_prefix("workers:")
                    .or_else(|| topic.strip_prefix("chat:"))
                    .unwrap_or_default();
                let state = self.app.state::<WebRemoteState>();
                Ok(scoped::may_view_workers(&state.devices(), scope, space_id)
                    .then(|| self.app.state::<StateStream>().topic_value(topic))
                    .flatten()
                    .unwrap_or(serde_json::Value::Null))
            }
            _ if topic.starts_with("explorer:") => {
                let root_id = topic
                    .strip_prefix("explorer:")
                    .map(|rest| rest.strip_suffix(":meta").unwrap_or(rest))
                    .unwrap_or("");
                if !doc.explorer_roots.contains_key(root_id) {
                    return Err(AccessError::not_found("explorer root not owned"));
                }
                let stream = self.app.state::<StateStream>();
                stream
                    .topic_value(topic)
                    .ok_or_else(|| AccessError::not_found("explorer topic unavailable"))
            }
            _ if topic.starts_with("git:") => {
                if !doc.scm_repos.contains_key(scoped::git_topic_repo(topic)) {
                    return Err(AccessError::not_found("repository not owned"));
                }
                let stream = self.app.state::<StateStream>();
                stream
                    .topic_value(topic)
                    .ok_or_else(|| AccessError::not_found("git topic unavailable"))
            }
            _ => Err(scoped::invalid_topic(topic)),
        }
    }

    pub(super) fn subscribe_toggle(
        &self,
        scope: &AccessScope,
        args: &serde_json::Value,
        subscribe: bool,
    ) -> Result<serde_json::Value, AccessError> {
        let token = args
            .get("token")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AccessError::invalid_request("missing token"))?;
        let topic = args
            .get("topic")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AccessError::invalid_request("missing topic"))?;
        if !scoped::legal_topic(topic) {
            return Err(scoped::invalid_topic(topic));
        }
        let mut docs = self.documents.lock().unwrap();
        let Some(doc) = docs.get_mut(token) else {
            return Err(scoped::stream_expired("scoped document expired"));
        };
        if !doc.matches_scope(scope) {
            let old = doc.clone();
            docs.remove(token);
            drop(docs);
            self.drop_document(token, &old, false);
            return Err(scoped::stream_expired("scoped document expired"));
        }
        let label = scoped::relay_label(&self.app, scope).ok();
        if subscribe {
            if topic.starts_with("space:") {
                let space_id = topic.strip_prefix("space:").unwrap_or_default();
                if !scope.space_ids.contains(space_id) {
                    return Err(AccessError::not_found("space not granted"));
                }
            }
            if let Some(space_id) = topic
                .strip_prefix("workers:")
                .or_else(|| topic.strip_prefix("chat:"))
            {
                let state = self.app.state::<WebRemoteState>();
                if !scoped::may_view_workers(&state.devices(), scope, space_id) {
                    return Err(AccessError::not_found("workers not granted"));
                }
            }
            if topic.starts_with("explorer:") {
                let root_id = topic
                    .strip_prefix("explorer:")
                    .map(|rest| rest.strip_suffix(":meta").unwrap_or(rest))
                    .unwrap_or("");
                if !doc.explorer_roots.contains_key(root_id) {
                    return Err(AccessError::not_found("explorer root not owned"));
                }
            }
            if topic.starts_with("git:") {
                owned_repo_root(doc, scoped::git_topic_repo(topic), "")?;
            }
            if let Some(label) = &label {
                let app = &self.app as &dyn TopicDemand;
                if topic.starts_with("explorer:") && !app.set_demand(label, topic, true) {
                    return Err(AccessError::not_found("explorer root unavailable"));
                }
                if topic.starts_with("git:") && !app.set_demand(label, topic, true) {
                    return Err(AccessError::not_found("repository unavailable"));
                }
            }
            let was_new = doc.subscriptions.insert(topic.to_string());
            if was_new {
                doc.needs_snapshot = true;
            }
        } else {
            if let Some(label) = &label {
                let app = &self.app as &dyn TopicDemand;
                if topic.starts_with("explorer:") || topic.starts_with("git:") {
                    let _ = app.set_demand(label, topic, false);
                }
            }
            // Keep `explorer_roots` even for `explorer:*`: a remount
            // unsubscribes `:meta` then resubscribes without reopening, and
            // must still own its root.
            doc.subscriptions.remove(topic);
            doc.needs_snapshot = true;
        }
        doc.bump();
        drop(docs);
        self.touch();
        let _ = label;
        Ok(serde_json::Value::Null)
    }

    pub(super) async fn poll(
        &self,
        args: &serde_json::Value,
        scope: &AccessScope,
    ) -> Result<serde_json::Value, AccessError> {
        let token = args
            .get("token")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AccessError::invalid_request("missing token"))?;
        let since = scoped::parse_since(args)?;
        // Subscribe before reading the revision so a change between that
        // read and the first wait cannot be lost.
        let mut rx = self.changes.subscribe();
        let (rev, needs_snapshot, poll) = {
            let mut docs = self.documents.lock().unwrap();
            let Some(doc) = docs.get_mut(token) else {
                return Err(scoped::stream_expired("scoped document expired"));
            };
            if !doc.matches_scope(scope) {
                let old = doc.clone();
                docs.remove(token);
                drop(docs);
                self.drop_document(token, &old, false);
                return Err(scoped::stream_expired("scoped document expired"));
            }
            (doc.rev, doc.needs_snapshot, doc.claim_poll())
        };
        let label = scoped::relay_label(&self.app, scope).ok();
        // Contract: full `replace` frames at one rev require
        // `snapshot: true` (stream.ts rejects same-rev replaces as
        // non-snapshot). Build frames from the live document captured
        // AFTER the wake, at the bumped rev — never from pre-wake state.
        let build_frames = |access: &Self,
                            doc: &scoped::RemoteDocument,
                            scope: &AccessScope|
         -> Result<Vec<serde_json::Value>, AccessError> {
            let mut out = Vec::new();
            for topic in doc.subscriptions.iter() {
                // A failed explorer read is not fatal to the poll: hand the
                // browser a null replace so it can remount instead of the
                // whole stream dying (`stream.ts` treats null as "reload").
                let data = match access.scoped_topic_frame(scope, doc, topic) {
                    Ok(data) => data,
                    Err(_) if null_on_topic_error(topic) => serde_json::Value::Null,
                    Err(err)
                        if err.code == "not_found"
                            && (names_other_space(topic, doc) || access.space_deleted(topic)) =>
                    {
                        serde_json::Value::Null
                    }
                    Err(err) => return Err(err),
                };
                if topic == "workspace" {
                    if let Some(doc) = access.documents.lock().unwrap().get_mut(token) {
                        doc.shown_space = data["activeId"].as_str().map(str::to_string);
                    }
                }
                // Pin the initial projection too, so another client navigating
                // later cannot change this page's first tab.
                if let Some(id) = topic.strip_prefix("space:") {
                    let tab = data["activeTabId"]
                        .as_u64()
                        .and_then(|n| u32::try_from(n).ok());
                    let displayed = doc.selected_space.as_ref().or(doc.shown_space.as_ref());
                    if displayed.is_some_and(|space| space == id) && doc.focused_tab != tab {
                        if let Some(tab) = tab {
                            let mut docs = access.documents.lock().unwrap();
                            if let Some(current) = docs.get_mut(token).filter(|d| d.rev == doc.rev)
                            {
                                current.focus_tab(tab);
                            }
                        }
                    }
                }
                out.push(serde_json::json!({
                    "topic": topic,
                    "rev": doc.rev,
                    "kind": "replace",
                    "data": data,
                }));
            }
            Ok(out)
        };
        let fresh_doc = |access: &Self| -> Result<scoped::RemoteDocument, AccessError> {
            let docs = access.documents.lock().unwrap();
            docs.get(token)
                .filter(|d| d.matches_scope(scope))
                .cloned()
                .ok_or_else(|| scoped::stream_expired("scoped document expired"))
        };
        // Immediate snapshot when owed or rev advanced past caller's since.
        let result: Result<serde_json::Value, AccessError> = (async {
            if needs_snapshot || since != rev {
                let scope = &self.host_page_spaces(token, scope)?;
                let doc = fresh_doc(self)?;
                let frames = build_frames(self, &doc, scope)?;
                let _ = label;
                return Ok(serde_json::json!({
                    "rev": doc.rev,
                    "snapshot": true,
                    "frames": frames,
                }));
            }
            let deadline = tokio::time::Instant::now() + scoped::POLL_WAIT;
            loop {
                let changed = tokio::time::timeout_at(deadline, rx.changed()).await;
                self.check_scope(scope)?;
                if !self.doc_matches(token, scope) {
                    return Err(scoped::stream_expired("scoped document expired"));
                }
                if !self.newest_poll(token, poll) {
                    return Err(AccessError::new(
                        "poll_replaced",
                        "a newer state poll took over",
                    ));
                }
                match changed {
                    Err(_) => {
                        return Ok(serde_json::json!({
                            "rev": rev,
                            "snapshot": false,
                            "frames": [],
                        }));
                    }
                    Ok(Err(_)) => {
                        return Err(scoped::stream_expired("change stream closed"));
                    }
                    Ok(Ok(())) => {
                        let current_rev = {
                            let docs = self.documents.lock().unwrap();
                            docs.get(token).map(|d| d.rev).unwrap_or(0)
                        };
                        if current_rev != rev {
                            // Bump once AFTER waking, then build fresh
                            // frames from live doc at the new rev.
                            {
                                let mut docs = self.documents.lock().unwrap();
                                if let Some(d) = docs.get_mut(token) {
                                    d.needs_snapshot = false;
                                    d.bump();
                                }
                            }
                            let scope = &self.host_page_spaces(token, scope)?;
                            let doc = fresh_doc(self)?;
                            let frames = build_frames(self, &doc, scope)?;
                            return Ok(serde_json::json!({
                                "rev": doc.rev,
                                "snapshot": true,
                                "frames": frames,
                            }));
                        }
                    }
                }
            }
        })
        .await;
        {
            let mut docs = self.documents.lock().unwrap();
            if let Some(doc) = docs.get_mut(token) {
                if result.is_ok() && needs_snapshot && doc.poll == poll {
                    doc.needs_snapshot = false;
                }
            }
        }
        result
    }

    pub(super) fn cached_snapshot(
        &self,
        scope: &AccessScope,
    ) -> Result<(TabSnapshot, tyller_state::workspace::Stamp), AccessError> {
        self.check_scope(scope)?;
        let (stamp, mut entries, private_tabs) = self
            .app
            .state::<WorkspaceService>()
            .remote_snapshot(scope)?;
        // Verify every exposed PTY against the live PtyState session identity,
        // owner and generation (leaf identity). Anything else stays null.
        let pty = self.app.state::<PtyState>();
        for entry in &mut entries {
            for pane in &mut entry.tab.panes {
                if let Some(id) = pane.pty_id {
                    let verified = pty.session_handle(id).is_some_and(|session| {
                        session.owner.as_ref() == "main" && session.pane_id == Some(pane.leaf_id)
                    });
                    if !verified {
                        pane.ended = true;
                        pane.pty_id = None;
                    }
                }
            }
        }
        self.app
            .state::<super::super::agent_state::AgentService>()
            .project_tabs(
                entries
                    .iter_mut()
                    .filter(|e| !private_tabs.contains(&e.tab.id)),
            );
        let key = (scope.device_id.clone(), scope.grant_epoch);
        let mut cache = self.cache.lock().unwrap();
        let version = match cache.get_mut(&key) {
            Some(cached) => {
                if cached.stamp != stamp || cached.tabs != entries {
                    cached.version = cached.version.saturating_add(1).max(1);
                    cached.stamp = stamp.clone();
                    cached.tabs = entries.clone();
                }
                cached.version
            }
            None => {
                cache.insert(
                    key,
                    CachedSnapshot {
                        version: 1,
                        stamp: stamp.clone(),
                        tabs: entries.clone(),
                    },
                );
                1
            }
        };
        Ok((
            TabSnapshot {
                version,
                tabs: entries,
            },
            stamp,
        ))
    }
}

/// Redacted wire payload: never `hostName` or the disk list.
pub(super) fn snapshot_payload(
    usage: &sysmon::ResourceUsage,
    sampled_at: u64,
    disk: Option<(u64, u64)>,
    (folder_bytes, folder_truncated): (Option<u64>, bool),
) -> serde_json::Value {
    serde_json::json!({
        "sampledAt": sampled_at,
        "cpuPercent": usage.cpu_percent,
        "cpuCount": usage.cpu_count,
        "memUsedBytes": usage.mem_used_bytes,
        "memTotalBytes": usage.mem_total_bytes,
        "disk": disk.map(|(used, total)| serde_json::json!({
            "usedBytes": used,
            "totalBytes": total,
        })),
        "folderBytes": folder_bytes,
        "folderTruncated": folder_truncated,
    })
}
