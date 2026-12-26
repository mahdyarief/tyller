//! The resource use a page may read.

use super::super::agent_state::now_ms;
use super::*;

impl SolidAccess {
    /// `{spaceId}` only; any other key is a caller bug.
    fn snapshot_space_id(args: &serde_json::Value) -> Result<String, AccessError> {
        only_string_arg(args, "spaceId")
    }

    pub(super) async fn sys_resource_snapshot(
        &self,
        scope: &AccessScope,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, AccessError> {
        let space_id = Self::snapshot_space_id(args)?;
        let (_display, canonical) = self.granted_local_root(scope, &space_id)?;
        let (usage, sampled_at) = self.resource_sample(&scope.device_id).await;
        let (folder_bytes, folder_truncated) = self.folder_walk(&space_id, canonical.clone());
        Ok(snapshot_payload(
            &usage,
            sampled_at,
            sysmon::disk_for(&canonical, &usage.disks),
            (folder_bytes, folder_truncated),
        ))
    }

    /// Per-device sample, at most once every 5 s. The caller gets the same
    /// `sampledAt` inside the window; never an error.
    async fn resource_sample(&self, device_id: &str) -> (sysmon::ResourceUsage, u64) {
        let cached = self
            .resources
            .lock()
            .unwrap()
            .samples
            .get(device_id)
            .map(|(u, a)| (u.clone(), *a));
        if let Some(hit) = cached.and_then(|(usage, at)| {
            let age = now_ms().saturating_sub(at);
            (age < RESOURCE_SAMPLE_WINDOW.as_millis() as u64).then_some((usage, at))
        }) {
            return hit;
        }
        let app = self.app.clone();
        let sampled = tauri::async_runtime::spawn_blocking(move || {
            sysmon::sample_for_remote(&app.state::<sysmon::SysMonState>())
        })
        .await
        .unwrap_or_else(|_| super::super::sysmon::ResourceUsage {
            cpu_percent: 0.0,
            mem_used_bytes: 0,
            mem_total_bytes: 0,
            tyller_bytes: 0,
            load1: None,
            cpu_count: 0,
            host_name: None,
            disks: Vec::new(),
        });
        let at = now_ms();
        self.resources
            .lock()
            .unwrap()
            .samples
            .insert(device_id.to_string(), (sampled.clone(), at));
        (sampled, at)
    }

    /// Per-space folder walk: cached for 60 s, one walk in flight, detached.
    /// Returns `(bytes, truncated)`; `(None, false)` before the first result.
    fn folder_walk(&self, space_id: &str, canonical: std::path::PathBuf) -> (Option<u64>, bool) {
        let known: BTreeSet<String> = self
            .workspace_service()
            .remote_inventory()
            .map(|spaces| spaces.into_iter().map(|s| s.id).collect())
            .unwrap_or_default();
        {
            let mut cache = self.resources.lock().unwrap();
            // Unknown spaces drop out here; the cache is only touched by
            // live commands, so this is the prune point.
            cache.walks.retain(|id, _| known.contains(id));
            if let Some(hit) = folder_walk_hit(&cache.walks, space_id) {
                return hit;
            }
            cache.walks.insert(
                space_id.to_string(),
                FolderWalk {
                    started: Instant::now(),
                    done: false,
                    bytes: None,
                    truncated: false,
                },
            );
        }
        let shared = Arc::clone(&self.resources);
        let key = space_id.to_string();
        tauri::async_runtime::spawn_blocking(move || {
            let result =
                sysmon::folder_size(&canonical, Instant::now() + sysmon::FOLDER_WALK_LIMIT);
            let mut cache = shared.lock().unwrap();
            if let Some(walk) = cache.walks.get_mut(&key) {
                walk.done = true;
                if let Ok(size) = result {
                    walk.bytes = Some(size.bytes);
                    walk.truncated = !size.complete || size.unreadable > 0;
                }
            }
        });
        (None, false)
    }
}

/// Cached walk younger than the window, else nothing (caller starts a walk).
pub(super) fn folder_walk_hit(
    walks: &HashMap<String, FolderWalk>,
    space_id: &str,
) -> Option<(Option<u64>, bool)> {
    let walk = walks.get(space_id)?;
    (walk.started.elapsed() < RESOURCE_WALK_WINDOW).then_some((walk.bytes, walk.truncated))
}
