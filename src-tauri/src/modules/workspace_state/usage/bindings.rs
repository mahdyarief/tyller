use super::*;
use tyller_state::workspace::PaneNode;

pub(super) type Occurrence = (String, Binding);

fn leaf_binding(node: &PaneNode) -> Option<(Option<u32>, Binding)> {
    let PaneNode::Leaf {
        pty_id,
        session: Some(session),
        host_id,
        pane_id,
        ..
    } = node
    else {
        return None;
    };
    let provider = session.agent.trim().to_ascii_lowercase();
    let session = session.session_id.trim().to_string();
    (!provider.is_empty() && !session.is_empty()).then(|| {
        (
            *pty_id,
            Binding {
                provider,
                session,
                worker: None,
                worker_name: None,
                folder: None,
                host: host_id.as_ref().map(|h| h.as_str().to_string()),
                pane: pane_id.as_ref().map(|p| p.as_str().to_string()),
                account: None,
                shared: false,
            },
        )
    })
}

fn each_leaf(node: &PaneNode, visit: &mut dyn FnMut(&PaneNode)) {
    match node {
        PaneNode::Leaf { .. } => visit(node),
        PaneNode::Split { children, .. } => {
            children.iter().for_each(|child| each_leaf(child, visit))
        }
    }
}

pub(super) fn collect_leaf_bindings(
    node: &PaneNode,
    space_id: &str,
    run: &dyn Fn(&str, u32) -> Option<String>,
    out: &mut Vec<Occurrence>,
) {
    each_leaf(node, &mut |leaf| {
        let Some((Some(pty), mut binding)) = leaf_binding(leaf) else {
            return;
        };
        binding.worker = run(space_id, pty);
        let duplicate = out.iter().any(|(space, other)| {
            space == space_id && same_session(other, &binding) && other.worker == binding.worker
        });
        if !duplicate {
            out.push((space_id.to_string(), binding));
        }
    });
}

fn same_session(a: &Binding, b: &Binding) -> bool {
    a.provider == b.provider && a.session == b.session
}

pub(super) fn collect_occurrences(model: &Workspace, workers: &Workers) -> Vec<Occurrence> {
    let run = |space: &str, pty: u32| workers.run_for_pty(space, pty);
    let mut out = Vec::new();
    for space in model.spaces() {
        for tab in &space.tabs {
            if let TabKind::Terminal(terminal) = &tab.kind {
                collect_leaf_bindings(&terminal.tree, &space.meta.id, &run, &mut out);
            }
        }
    }
    out
}

/// Same session bound in another space or to another worker cannot be
/// attributed without guessing.
pub(super) fn ambiguous(all: &[Occurrence], space_id: &str, binding: &Binding) -> bool {
    all.iter().any(|(space, other)| {
        same_session(other, binding) && (space != space_id || other.worker != binding.worker)
    })
}

/// Every session the space holds; one that is ambiguous is marked shared.
pub(super) fn bindings_for(all: &[Occurrence], space_id: &str) -> Vec<Binding> {
    all.iter()
        .filter(|(space, _)| space == space_id)
        .map(|(_, binding)| Binding {
            shared: ambiguous(all, space_id, binding),
            ..binding.clone()
        })
        .collect()
}

pub(super) fn collect_bindings(
    model: &Workspace,
    space_id: &str,
    workers: &Workers,
) -> Vec<Binding> {
    let all = collect_occurrences(model, workers);
    let mut bindings = bindings_for(&all, space_id);
    for binding in &mut bindings {
        let run = binding.worker.as_deref();
        binding.worker_name = run.and_then(|run| workers.run_name(run));
        binding.folder = run.and_then(|run| workers.run_folder(run));
        binding.account = run.and_then(|run| workers.run_account(run));
    }
    // After a host restart a pane keeps its session before it is opened again.
    // The space still holds it, unless it already runs somewhere else.
    let trees = model
        .spaces()
        .iter()
        .filter(|space| space.meta.id == space_id);
    for tab in trees.flat_map(|space| &space.tabs) {
        let TabKind::Terminal(terminal) = &tab.kind else {
            continue;
        };
        each_leaf(&terminal.tree, &mut |leaf| {
            if let Some((None, binding)) = leaf_binding(leaf) {
                if !bindings.iter().any(|b| same_session(b, &binding)) {
                    let shared = all.iter().any(|(_, other)| same_session(other, &binding));
                    bindings.push(Binding { shared, ..binding });
                }
            }
        });
    }
    bindings
}

pub(super) fn ending_leaf(node: &PaneNode, pty_id: u32) -> Option<Binding> {
    let mut found = None;
    each_leaf(node, &mut |leaf| {
        if let Some((Some(pty), binding)) = leaf_binding(leaf) {
            if pty == pty_id && found.is_none() {
                found = Some(binding);
            }
        }
    });
    found
}

#[cfg(test)]
pub(super) fn ending_leaf_session(node: &PaneNode, pty_id: u32) -> Option<(String, String)> {
    ending_leaf(node, pty_id).map(|binding| (binding.provider, binding.session))
}
