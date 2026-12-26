//! The documents of the open pages, and what each one shows.

use super::*;

pub(super) fn bump_docs_for_topic(
    docs: &mut std::collections::HashMap<String, scoped::RemoteDocument>,
    topic: &str,
) -> bool {
    let mut touched = false;
    for doc in docs.values_mut() {
        if doc.subscriptions.contains(topic) {
            doc.bump();
            touched = true;
        }
    }
    touched
}

/// Selects the Space and tab in the documents bound to `scope`, as `openTab` does.
pub(super) fn select_docs_for_scope(
    docs: &mut HashMap<String, scoped::RemoteDocument>,
    scope: &AccessScope,
    space_id: &str,
    tab_id: u32,
) -> Result<(), AccessError> {
    let tokens: Vec<String> = docs
        .iter()
        .filter(|(_, doc)| doc.matches_scope(scope))
        .map(|(token, _)| token.clone())
        .collect();
    if tokens.is_empty() {
        return Err(scoped::stream_expired("scoped document expired"));
    }
    for token in &tokens {
        if let Some(doc) = docs.get_mut(token) {
            doc.selected_space = Some(space_id.to_string());
            doc.focus_tab(tab_id);
            doc.needs_snapshot = true;
            doc.bump();
        }
    }
    Ok(())
}

/// The Space that has this tab: the one shown, else another granted one.
pub(super) fn space_with_tab<'a>(
    shown: &'a str,
    granted: impl IntoIterator<Item = &'a String>,
    tab_id: u32,
    view: impl Fn(&str) -> Result<serde_json::Value, AccessError>,
) -> Result<Option<(&'a str, serde_json::Value)>, AccessError> {
    let has_tab = |view: &serde_json::Value| {
        view["tabs"].as_array().is_some_and(|tabs| {
            tabs.iter()
                .any(|tab| tab["id"].as_u64() == Some(tab_id.into()))
        })
    };
    let first = view(shown)?;
    if has_tab(&first) {
        return Ok(Some((shown, first)));
    }
    Ok(granted
        .into_iter()
        .filter(|id| id.as_str() != shown)
        .filter_map(|id| Some((id.as_str(), view(id).ok()?)))
        .find(|(_, view)| has_tab(view)))
}

pub(super) fn doc_scope(doc: &scoped::RemoteDocument) -> AccessScope {
    AccessScope {
        device_id: doc.device_id.clone(),
        tab: String::new(),
        session_id: doc.session_id.clone(),
        document_id: doc.document_id.clone(),
        grant_epoch: doc.grant_epoch,
        space_ids: Default::default(),
    }
}

/// A listed space may go away without ending the page; the one it shows only
/// when it was deleted.
pub(super) fn names_other_space(topic: &str, doc: &scoped::RemoteDocument) -> bool {
    topic.strip_prefix("space:").is_some_and(|id| {
        doc.shown_space.as_deref().is_some_and(|shown| shown != id)
            && doc.selected_space.as_deref() != Some(id)
    })
}

impl SolidAccess {
    pub(crate) fn touch(&self) {
        if let Ok(mut docs) = self.documents.lock() {
            for doc in docs.values_mut() {
                doc.bump();
                doc.needs_snapshot = true;
            }
        }
        // A woken poll must already see the new revision.
        self.changes.send_modify(|version| *version += 1);
    }

    /// Wake only docs subscribed to `topic`. Other docs keep their rev unchanged
    /// so their poll loops continue waiting.
    pub(crate) fn touch_topic(&self, _label: &str, topic: &str) {
        // Only publish the filtered CLI decisions derived from agent entities.
        if topic == "agents" {
            if let Ok(mut docs) = self.documents.lock() {
                bump_docs_for_topic(&mut docs, "cli-decisions");
            }
            self.changes.send_modify(|version| *version += 1);
            return;
        }
        let touched = if let Ok(mut docs) = self.documents.lock() {
            bump_docs_for_topic(&mut docs, topic)
        } else {
            false
        };
        if touched {
            self.changes.send_modify(|version| *version += 1);
        }
    }

    pub(super) fn mint_document(&self, scope: &AccessScope) -> String {
        let token = scoped::mint_token();
        let mut docs = self.documents.lock().unwrap();
        docs.insert(token.clone(), scoped::RemoteDocument::new(scope));
        token
    }

    pub(super) fn select_for_scope(
        &self,
        scope: &AccessScope,
        space_id: &str,
        tab_id: u32,
    ) -> Result<(), AccessError> {
        select_docs_for_scope(&mut self.documents.lock().unwrap(), scope, space_id, tab_id)?;
        self.touch();
        Ok(())
    }

    /// The page goes on with the space its workspace frame names instead.
    pub(super) fn space_deleted(&self, topic: &str) -> bool {
        topic
            .strip_prefix("space:")
            .is_some_and(|id| self.workspace_service().is_deleted(id))
    }

    pub(super) fn newest_poll(&self, token: &str, poll: u64) -> bool {
        let docs = self.documents.lock().unwrap();
        docs.get(token).is_some_and(|d| d.poll == poll)
    }

    pub(super) fn doc_matches(&self, token: &str, scope: &AccessScope) -> bool {
        let docs = self.documents.lock().unwrap();
        docs.get(token).is_some_and(|d| d.matches_scope(scope))
    }

    /// Live documents bound to scope (exact session + device + document + epoch when present).
    /// Used by token-less workspace/explorer commands (contract wire payload has no token).
    /// The Space this page shows: the one it picked, else the active one.
    pub(super) fn shown_space(
        &self,
        scope: &AccessScope,
        tokens: &[String],
    ) -> Result<String, AccessError> {
        let selected = {
            let docs = self.documents.lock().unwrap();
            tokens
                .iter()
                .find_map(|t| docs.get(t).and_then(|d| d.selected_space.clone()))
        };
        if let Some(space) = selected {
            return Ok(space);
        }
        self.workspace_service()
            .remote_workspace_view(
                scope,
                &self.app.state::<WebRemoteState>().devices(),
                None,
                scoped::relay_label(&self.app, scope).ok().as_deref(),
            )
            .ok()
            .and_then(|view| {
                view.get("activeId")
                    .and_then(|v| v.as_str())
                    .map(str::to_string)
            })
            .ok_or_else(|| AccessError::not_found("no active space"))
    }

    /// A new tab of this page joins the main tab the page shows, not the one the
    /// desktop or another page used last.
    pub(super) fn use_shown_tab(
        &self,
        scope: &AccessScope,
        space_id: &str,
    ) -> Result<(), AccessError> {
        let shown = {
            let docs = self.documents.lock().unwrap();
            docs.values()
                .filter(|doc| doc.matches_scope(scope))
                .find_map(|doc| doc.focused_tab)
        };
        match shown {
            Some(tab_id) => self.workspace_service().remote_use_card(space_id, tab_id),
            None => Ok(()),
        }
    }

    pub(super) fn scoped_doc_tokens(
        &self,
        scope: &AccessScope,
    ) -> Result<Vec<String>, AccessError> {
        let docs = self.documents.lock().unwrap();
        let toks: Vec<String> = docs
            .iter()
            .filter(|(_, d)| d.matches_scope(scope))
            .map(|(t, _)| t.clone())
            .collect();
        if toks.is_empty() {
            return Err(scoped::stream_expired("scoped document expired"));
        }
        Ok(toks)
    }

    /// Teardown: forget docs stuck on a dead scope, release their explorer
    /// roots and demand. `is_newer` keeps a scope that another document already
    /// carries current (a reloaded tab).
    pub(super) fn drop_document(&self, key: &str, doc: &scoped::RemoteDocument, is_newer: bool) {
        let label = self
            .labels
            .lock()
            .unwrap()
            .get(key)
            .cloned()
            .or_else(|| scoped::relay_label(&self.app, &doc_scope(doc)).ok());
        let Some(label) = label else { return };
        if is_newer {
            return;
        }
        self.drop_outstanding_keyed(key, &label, doc);
    }

    pub(crate) fn drop_by_label_public(&self, label: &str) {
        self.drop_by_label(label);
    }

    /// Session teardown reached from the relay manager: every document whose
    /// relay label `label` is closed can no longer outlive it.
    fn drop_by_label(&self, label: &str) {
        let dead: Vec<String> = {
            let known: Vec<String> = self
                .labels
                .lock()
                .unwrap()
                .iter()
                .filter(|(_, l)| l.as_str() == label)
                .map(|(k, _)| k.clone())
                .collect();
            let mut docs = self.documents.lock().unwrap();
            let matched: Vec<String> = docs
                .iter()
                .filter(|(t, d)| {
                    known.iter().any(|k| k == *t)
                        || scoped::relay_label(&self.app, &doc_scope(d)).is_ok_and(|l| l == label)
                })
                .map(|(t, _)| t.clone())
                .collect();
            for token in &matched {
                docs.remove(token);
            }
            matched
        };
        let app = &self.app as &dyn TopicDemand;
        app.set_demand(label, "", false);
        app.close_window(label);
        self.labels
            .lock()
            .unwrap()
            .retain(|k, _| !dead.iter().any(|d| d == k));
    }

    fn drop_outstanding_keyed(&self, _key: &str, label: &str, doc: &scoped::RemoteDocument) {
        let app = &self.app as &dyn TopicDemand;
        for topic in &doc.subscriptions {
            if topic.starts_with("explorer:") || topic.starts_with("git:") {
                let _ = app.set_demand(label, topic, false);
            }
        }
        for root_id in doc.explorer_roots.keys() {
            let topic = format!("explorer:{}:meta", root_id);
            let _ = app.set_demand(label, &topic, false);
        }
    }
}
