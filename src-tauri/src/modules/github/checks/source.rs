//! Local discovery never contacts a service for a capability query. Only an
//! explicit check can ask gh which repository it actually uses.
use super::*;
use crate::modules::git::{open_worktree, remote_config};
use crate::modules::github::{gh::Variable, item, Github};
use crate::modules::workspace::{WorkspaceEnv, WorkspaceRegistry};
use serde_json::Value;

const QUERY: &str = "query($owner:String!,$name:String!,$number:Int!){\
 repository(owner:$owner,name:$name){nameWithOwner pullRequest(number:$number){\
 number state isDraft headRefOid commits(last:1){nodes{commit{oid statusCheckRollup{state}}}}}}}";

pub(super) struct Local<'a>(pub &'a WorkspaceRegistry);

fn configured(config: &str) -> Option<GithubRepo> {
    // A fork, a non-default remote or an Enterprise host needs gh discovery.
    let mut rows = config.lines();
    let (key, url) = rows.next()?.split_once(' ')?;
    if !key.ends_with(".url") || rows.next().is_some() {
        return None;
    }
    let info = tyller_state::history::parse_remote_web_url(Some(url))?;
    if info.hostname != "github.com" {
        return None;
    }
    let repo = GithubRepo {
        host: info.hostname,
        owner: info.owner,
        name: info.repo,
    };
    is_link(&format!("https://{}/pull/1", name(&repo))).then_some(repo)
}

fn remote(registry: &WorkspaceRegistry, folder: &str) -> Option<(PathBuf, String)> {
    let worktree = open_worktree(registry, folder, &WorkspaceEnv::Local).ok()?;
    let config = remote_config(&worktree).ok()?;
    (!config.is_empty()).then_some((worktree.local_path, config))
}

fn reader() -> &'static Github {
    static CLIENT: LazyLock<Github> = LazyLock::new(|| Github {
        timeout: Some(std::time::Duration::from_secs(8)),
        ..Github::default()
    });
    &CLIENT
}

/// The second value says gh can be tried, never that it has access.
pub(crate) fn capability(registry: &WorkspaceRegistry, folder: &str) -> (Option<String>, bool) {
    reader().task_capability(registry, folder)
}

impl Github {
    pub(in super::super) fn task_capability(
        &self,
        registry: &WorkspaceRegistry,
        folder: &str,
    ) -> (Option<String>, bool) {
        let Some((path, config)) = remote(registry, folder) else {
            return (None, false);
        };
        let known = self.folders.lock().ok().and_then(|all| {
            all.get(&path)
                .filter(|(saved, _)| saved == &config)
                .map(|(_, repo)| repo.clone())
        });
        let repo = known.unwrap_or_else(|| configured(&config));
        (repo.as_ref().map(name), self.program().is_ok())
    }
}

impl Source for Local<'_> {
    fn repository(&self, scope: &Scope) -> Option<GithubRepo> {
        reader()
            .discover(self.0, &scope.root, &WorkspaceEnv::Local, None)
            .ok()
    }

    fn current(&self, scope: &Scope, repo: &GithubRepo) -> bool {
        super::capability(self.0, &scope.root).0.as_deref() == Some(&name(repo))
    }

    fn read(&self, repo: &GithubRepo, number: u32) -> Option<Seen> {
        reader().task_pull(repo, number)
    }
}

impl Github {
    pub(in super::super) fn task_pull(&self, repo: &GithubRepo, number: u32) -> Option<Seen> {
        self.admit(repo).ok()?;
        let vars = [
            ("owner", Variable::Text(&repo.owner)),
            ("name", Variable::Text(&repo.name)),
            ("number", Variable::Number(number)),
        ];
        let data = self.query(&repo.host, QUERY, &vars, None).ok()?;
        parse(repo, number, &data["repository"])
    }
}

fn parse(repo: &GithubRepo, number: u32, data: &Value) -> Option<Seen> {
    let pull = &data["pullRequest"];
    let head = pull["headRefOid"].as_str()?;
    let commit = &pull["commits"]["nodes"][0]["commit"];
    if !data["nameWithOwner"]
        .as_str()?
        .eq_ignore_ascii_case(&format!("{}/{}", repo.owner, repo.name))
        || pull["number"] != number
        || head.len() != 40
        || !head.bytes().all(|b| b.is_ascii_hexdigit())
        || commit["oid"] != head
        || !matches!(pull["state"].as_str()?, "OPEN" | "CLOSED" | "MERGED")
    {
        return None;
    }
    Some(Seen {
        number,
        state: item::state_of(pull),
        head: head.into(),
        checks: item::rollup_state(&commit["statusCheckRollup"]["state"]),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn local_identity_requires_one_unambiguous_remote_and_never_exposes_userinfo() {
        for url in [
            "git@github.com:O/R.git",
            "https://user@example.invalid@github.com/O/R.git",
        ] {
            assert_eq!(
                name(&configured(&format!("remote.origin.url {url}")).unwrap()),
                "github.com/o/r"
            );
        }
        assert!(configured(
            "remote.origin.url git@github.com:o/r\nremote.fork.url git@github.com:o/f"
        )
        .is_none());
        assert!(configured("remote.origin.url git@gitlab.com:o/r").is_none());
    }

    #[test]
    fn partial_or_mismatched_results_cannot_supply_a_head_or_checks() {
        let repo = configured("remote.origin.url git@github.com:o/r").unwrap();
        let head = "a".repeat(40);
        let mut value = json!({"nameWithOwner":"o/R","pullRequest":{"number":12,"state":"MERGED","headRefOid":head,
            "commits":{"nodes":[{"commit":{"oid":head,"statusCheckRollup":{"state":"SUCCESS"}}}]}}});
        let got = parse(&repo, 12, &value).unwrap();
        assert_eq!(
            (got.state, got.checks),
            (State::Merged, Some(Checks::Passed))
        );
        assert!(parse(&repo, 13, &value).is_none());
        assert!(parse(&repo, 12, &Value::Null).is_none());
        value["pullRequest"]["headRefOid"] = json!("b".repeat(40));
        assert!(parse(&repo, 12, &value).is_none());
    }
}
