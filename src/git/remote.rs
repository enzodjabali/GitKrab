use super::error::{GitError, GitResult};
use super::repository::Repository;

#[derive(Clone, Debug, PartialEq, Eq)]
enum TrackingReference {
    Direct { name: String, target: String },
    Symbolic { name: String, target: String },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RemoteState {
    settings: Vec<(String, String)>,
    references: Vec<TrackingReference>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PullMode {
    FastForwardIfPossible,
    FastForwardOnly,
    Rebase,
}

impl PullMode {
    fn flag(&self) -> &'static str {
        match self {
            PullMode::FastForwardIfPossible => "--ff",
            PullMode::FastForwardOnly => "--ff-only",
            PullMode::Rebase => "--rebase",
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            PullMode::FastForwardIfPossible => "Pull (fast-forward if possible)",
            PullMode::FastForwardOnly => "Pull (fast-forward only)",
            PullMode::Rebase => "Pull (rebase)",
        }
    }
}

impl Repository {
    pub fn fetch_all(&self) -> GitResult<()> {
        self.git()
            .args(["fetch", "--all", "--prune", "--quiet"])
            .run()
    }

    pub fn fetch_all_without_prompts(&self) -> GitResult<()> {
        self.git()
            .args(["fetch", "--all", "--prune", "--quiet"])
            .without_prompts()
            .run()
    }

    pub fn fetch_remote(&self, remote: &str) -> GitResult<()> {
        self.git()
            .args(["fetch", "--prune", "--quiet", "--", remote])
            .run()
    }

    pub fn pull(&self, mode: PullMode) -> GitResult<()> {
        self.git()
            .args(["pull", "--no-edit", "--quiet", mode.flag()])
            .run()
    }

    pub fn push_branch(
        &self,
        remote: &str,
        branch: &str,
        remote_branch: &str,
        set_upstream: bool,
        force: bool,
    ) -> GitResult<()> {
        let mut command = self.git().args(["push", "--quiet"]);
        if set_upstream {
            command = command.arg("--set-upstream");
        }
        if force && branch == remote_branch {
            command = command.args(["--force-with-lease", "--force-if-includes"]);
        } else if force {
            command =
                command.arg(self.lease_over_integrated_commits(remote, branch, remote_branch)?);
        }
        let pushed = command
            .arg(remote)
            .arg(format!("refs/heads/{branch}:refs/heads/{remote_branch}"))
            .run();
        match pushed {
            Err(error) if force && refused_over_unseen_commits(&error) => {
                Err(unseen_commits_error(remote, branch, remote_branch))
            }
            pushed => pushed,
        }
    }

    fn lease_over_integrated_commits(
        &self,
        remote: &str,
        branch: &str,
        remote_branch: &str,
    ) -> GitResult<String> {
        let tracking = self
            .git()
            .args(["rev-parse", "--verify", "--quiet"])
            .arg(format!("refs/remotes/{remote}/{remote_branch}^{{commit}}"))
            .accept_exit_code(1)
            .text()?;
        let tracking = tracking.trim();
        if !tracking.is_empty() {
            let integrated = self
                .git()
                .args(["rev-list", "--walk-reflogs"])
                .arg(format!("refs/heads/{branch}"))
                .text()?;
            let missing = self
                .git()
                .args(["rev-list", "--max-count=1", tracking])
                .arg(format!("^refs/heads/{branch}"))
                .arg("--stdin")
                .input(
                    integrated
                        .lines()
                        .map(|commit| format!("^{commit}\n"))
                        .collect::<String>(),
                )
                .text()?;
            if !missing.trim().is_empty() {
                return Err(unseen_commits_error(remote, branch, remote_branch));
            }
        }
        Ok(format!(
            "--force-with-lease=refs/heads/{remote_branch}:{tracking}"
        ))
    }

    pub fn push_destination(&self, branch: &str) -> GitResult<Option<(String, String)>> {
        let push_remote = self
            .git()
            .args(["for-each-ref", "--format=%(push:remotename)"])
            .arg(format!("refs/heads/{branch}"))
            .text()?;
        let push_remote = push_remote.trim_end();
        if push_remote.is_empty() || push_remote == "." {
            return Ok(None);
        }
        let same_remote = self.setting(&format!("branch.{branch}.remote"))? == push_remote;
        let merge = self.setting(&format!("branch.{branch}.merge"))?;
        let upstream_branch = merge.strip_prefix("refs/heads/");
        let remote_branch = match self.setting("push.default")?.as_str() {
            "current" | "matching" => Some(branch),
            _ if same_remote => upstream_branch,
            "upstream" => None,
            _ => Some(branch),
        };
        Ok(remote_branch.map(|name| (push_remote.to_string(), name.to_string())))
    }

    fn setting(&self, key: &str) -> GitResult<String> {
        let value = self
            .git()
            .args(["config", "--get", "--", key])
            .accept_exit_code(1)
            .text()?;
        Ok(value.trim().to_string())
    }

    pub fn delete_remote_branch(&self, remote: &str, branch: &str) -> GitResult<()> {
        self.delete_remote_branches(remote, &[branch])
    }

    pub fn delete_remote_branches(&self, remote: &str, branches: &[&str]) -> GitResult<()> {
        self.git()
            .args(["push", "--quiet", remote, "--delete"])
            .args(branches.iter().map(|branch| format!("refs/heads/{branch}")))
            .run()
    }

    pub fn push_tag(&self, remote: &str, tag: &str) -> GitResult<()> {
        self.git()
            .args(["push", "--quiet", remote])
            .arg(format!("refs/tags/{tag}"))
            .run()
    }

    pub fn delete_remote_tag(&self, remote: &str, tag: &str) -> GitResult<()> {
        self.git()
            .args(["push", "--quiet", remote, "--delete"])
            .arg(format!("refs/tags/{tag}"))
            .run()
    }

    pub fn add_remote(&self, name: &str, url: &str) -> GitResult<()> {
        self.git().args(["remote", "add", "--", name, url]).run()
    }

    pub fn remove_remote(&self, name: &str) -> GitResult<()> {
        self.git().args(["remote", "remove", "--", name]).run()
    }

    pub fn remote_state(&self, name: &str) -> GitResult<RemoteState> {
        let settings = self.local_settings(r"^(remote|branch)\.")?;
        let tracking_branches: Vec<&str> = settings
            .iter()
            .filter(|(key, value)| value == name && setting_name(key, "branch") == Some("remote"))
            .filter_map(|(key, _)| subsection(key, "branch"))
            .collect();
        let kept: Vec<(String, String)> = settings
            .iter()
            .filter(|(key, value)| {
                subsection(key, "remote") == Some(name)
                    || (key == "remote.pushdefault" && value == name)
                    || (setting_name(key, "branch") == Some("pushremote") && value == name)
                    || (matches!(setting_name(key, "branch"), Some("remote" | "merge"))
                        && subsection(key, "branch")
                            .is_some_and(|branch| tracking_branches.contains(&branch)))
            })
            .cloned()
            .collect();
        let output = self
            .git()
            .args([
                "for-each-ref",
                "--format=%(refname)%00%(objectname)%00%(symref)",
            ])
            .arg(format!("refs/remotes/{name}/"))
            .text()?;
        let references = output
            .lines()
            .filter_map(|line| {
                let mut fields = line.split('\0');
                let name = fields.next()?.to_string();
                let target = fields.next()?.to_string();
                Some(match fields.next().filter(|symref| !symref.is_empty()) {
                    Some(symref) => TrackingReference::Symbolic {
                        name,
                        target: symref.to_string(),
                    },
                    None => TrackingReference::Direct { name, target },
                })
            })
            .collect();
        Ok(RemoteState {
            settings: kept,
            references,
        })
    }

    pub fn restore_remote(&self, name: &str, state: &RemoteState) -> GitResult<()> {
        if self.remotes()?.iter().any(|remote| remote.name == name) {
            return Err(GitError::Io(format!(
                "A remote named {name} exists again, remove it before undoing"
            )));
        }
        self.restore_settings(&state.settings)?;
        let (direct, symbolic): (Vec<&TrackingReference>, Vec<&TrackingReference>) = state
            .references
            .iter()
            .partition(|reference| matches!(reference, TrackingReference::Direct { .. }));
        for reference in direct.into_iter().chain(symbolic) {
            match reference {
                TrackingReference::Direct { name, target } => {
                    self.git().args(["update-ref", "--", name, target]).run()?
                }
                TrackingReference::Symbolic { name, target } => self
                    .git()
                    .args(["symbolic-ref", "--", name, target])
                    .run()?,
            }
        }
        Ok(())
    }

    pub fn restore_settings(&self, settings: &[(String, String)]) -> GitResult<()> {
        for (key, value) in settings {
            let existing = self
                .git()
                .args(["config", "--local", "--null", "--get-all", "--", key])
                .accept_exit_code(1)
                .text()?;
            if !existing.split('\0').any(|current| current == value) {
                self.git()
                    .args(["config", "--local", "--add", "--", key, value])
                    .run()?;
            }
        }
        Ok(())
    }

    pub(super) fn local_settings(&self, pattern: &str) -> GitResult<Vec<(String, String)>> {
        let output = self
            .git()
            .args(["config", "--local", "--null", "--get-regexp", pattern])
            .accept_exit_code(1)
            .text()?;
        Ok(output
            .split('\0')
            .filter(|entry| !entry.is_empty())
            .map(|entry| {
                let (key, value) = entry.split_once('\n').unwrap_or((entry, ""));
                (key.to_string(), value.to_string())
            })
            .collect())
    }

    pub fn rename_remote(&self, old_name: &str, new_name: &str) -> GitResult<()> {
        self.git()
            .args(["remote", "rename", "--", old_name, new_name])
            .run()
    }

    pub fn set_remote_url(&self, name: &str, url: &str) -> GitResult<()> {
        self.git()
            .args(["remote", "set-url", "--", name, url])
            .run()
    }
}

pub fn rejected_as_non_fast_forward(error: &GitError) -> bool {
    let GitError::CommandFailed { message, .. } = error else {
        return false;
    };
    message.lines().map(str::trim).any(|line| {
        line.starts_with("! [rejected]")
            && (line.ends_with("(non-fast-forward)") || line.ends_with("(fetch first)"))
    })
}

fn refused_over_unseen_commits(error: &GitError) -> bool {
    let GitError::CommandFailed { message, .. } = error else {
        return false;
    };
    message.lines().map(str::trim).any(|line| {
        line.starts_with("! [rejected]")
            && (line.ends_with("(remote ref updated since checkout)")
                || line.ends_with("(stale info)"))
    })
}

fn unseen_commits_error(remote: &str, branch: &str, remote_branch: &str) -> GitError {
    GitError::Io(format!(
        "{remote}/{remote_branch} has commits that {branch} never had, pull them before forcing the push"
    ))
}

pub(super) fn subsection<'a>(key: &'a str, section: &str) -> Option<&'a str> {
    let rest = key.strip_prefix(section)?.strip_prefix('.')?;
    rest.rfind('.').map(|end| &rest[..end])
}

fn setting_name<'a>(key: &'a str, section: &str) -> Option<&'a str> {
    subsection(key, section)?;
    key.rsplit('.').next()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::test_support::TestRepository;
    use crate::git::{Branch, RemoteBranch};

    fn branch(test: &TestRepository, name: &str) -> Branch {
        let remotes = test.repository.remotes().unwrap();
        let references = test.repository.references(&remotes).unwrap();
        references
            .branches
            .into_iter()
            .find(|branch| branch.name == name)
            .unwrap()
    }

    #[test]
    fn accepts_the_remote_names_git_accepts() {
        let test = TestRepository::new();

        for name in [
            "upstream",
            "team/fork",
            "my fork",
            "a..b",
            "fork.lock",
            "fork/",
        ] {
            let added = test.repository.add_remote(name, "/some/where").is_ok();
            assert_eq!(Repository::is_valid_remote_name(name), added, "{name}");
        }
    }

    fn remote_branches(test: &TestRepository) -> Vec<RemoteBranch> {
        let remotes = test.repository.remotes().unwrap();
        test.repository
            .references(&remotes)
            .unwrap()
            .remote_branches
    }

    #[test]
    fn pushes_and_tracks_a_branch() {
        let test = TestRepository::with_remote();
        test.commit_file("a.txt", "a\n", "First");

        test.repository
            .push_branch("origin", "main", "main", true, false)
            .unwrap();

        assert_eq!(
            branch(&test, "main").upstream.as_deref(),
            Some("origin/main")
        );
        test.commit_file("a.txt", "b\n", "Second");
        assert_eq!(branch(&test, "main").ahead, 1);
        test.repository
            .push_branch("origin", "main", "main", false, false)
            .unwrap();
        assert_eq!(branch(&test, "main").ahead, 0);
    }

    #[test]
    fn sets_an_upstream_that_is_fetched_or_not_pushed_yet() {
        let test = TestRepository::with_remote();
        test.commit_file("a.txt", "a\n", "First");
        test.repository
            .push_branch("origin", "main", "main", false, false)
            .unwrap();
        test.repository
            .create_branch("feature", "HEAD", false)
            .unwrap();

        test.repository
            .set_upstream_branch("feature", "origin", "main")
            .unwrap();
        assert_eq!(
            branch(&test, "feature").upstream.as_deref(),
            Some("origin/main")
        );

        test.repository
            .set_upstream_branch("feature", "origin", "feature")
            .unwrap();
        assert_eq!(
            test.git(&["config", "branch.feature.merge"]).trim(),
            "refs/heads/feature"
        );
        assert_eq!(
            test.repository.push_destination("feature").unwrap(),
            Some(("origin".to_string(), "feature".to_string()))
        );
    }

    #[test]
    fn fetches_and_pulls_what_others_pushed() {
        let test = TestRepository::with_remote();
        test.commit_file("a.txt", "a\n", "First");
        test.repository
            .push_branch("origin", "main", "main", true, false)
            .unwrap();
        let other = test.clone_remote();
        other.commit_file("b.txt", "b\n", "From a colleague");
        other
            .repository
            .push_branch("origin", "main", "main", false, false)
            .unwrap();

        test.repository.fetch_all().unwrap();
        assert_eq!(branch(&test, "main").behind, 1);

        test.repository.pull(PullMode::FastForwardOnly).unwrap();
        assert_eq!(branch(&test, "main").behind, 0);
        assert_eq!(test.read("b.txt"), "b\n");
    }

    #[test]
    fn rejects_a_diverged_push_unless_forced() {
        let test = TestRepository::with_remote();
        test.commit_file("a.txt", "a\n", "First");
        test.repository
            .push_branch("origin", "main", "main", true, false)
            .unwrap();
        test.git(&["commit", "--quiet", "--amend", "-m", "First, reworded"]);

        let rejected = test
            .repository
            .push_branch("origin", "main", "main", false, false);
        assert!(rejected.is_err());

        test.repository
            .push_branch("origin", "main", "main", false, true)
            .unwrap();
        assert_eq!(branch(&test, "main").ahead, 0);
    }

    #[test]
    fn recognises_a_push_rejected_for_missing_remote_commits() {
        let test = TestRepository::with_remote();
        test.commit_file("a.txt", "a\n", "First");
        test.repository
            .push_branch("origin", "main", "main", true, false)
            .unwrap();
        let colleague = test.clone_remote();
        colleague.commit_file("b.txt", "b\n", "From a colleague");
        colleague.git(&["push", "--quiet", "origin", "main"]);
        test.commit_file("c.txt", "c\n", "Mine");

        let unfetched = test
            .repository
            .push_branch("origin", "main", "main", false, false)
            .unwrap_err();
        assert!(rejected_as_non_fast_forward(&unfetched));

        test.repository.fetch_all().unwrap();
        let fetched = test
            .repository
            .push_branch("origin", "main", "main", false, false)
            .unwrap_err();
        assert!(rejected_as_non_fast_forward(&fetched));
    }

    #[test]
    fn tells_refusals_by_the_remote_apart_from_missing_commits() {
        let desk = TestRepository::new();
        desk.git(&["config", "receive.denyCurrentBranch", "refuse"]);
        desk.commit_file("a.txt", "a\n", "First");
        let test = TestRepository::new();
        test.repository
            .add_remote("desk", &desk.repository.root().display().to_string())
            .unwrap();
        test.repository.fetch_remote("desk").unwrap();
        test.git(&["reset", "--quiet", "--hard", "desk/main"]);
        test.commit_file("b.txt", "b\n", "Second");

        let refused = test
            .repository
            .push_branch("desk", "main", "main", false, false)
            .unwrap_err();
        assert!(refused.to_string().contains("[remote rejected]"));
        assert!(!rejected_as_non_fast_forward(&refused));

        let unauthenticated = GitError::CommandFailed {
            command: "git push --quiet origin refs/heads/main:refs/heads/main".to_string(),
            message: "fatal: Authentication failed for 'https://host/repo.git/'".to_string(),
        };
        assert!(!rejected_as_non_fast_forward(&unauthenticated));
    }

    #[test]
    fn rebases_when_pulling_with_rebase() {
        let test = TestRepository::with_remote();
        test.commit_file("a.txt", "a\n", "First");
        test.repository
            .push_branch("origin", "main", "main", true, false)
            .unwrap();
        let other = test.clone_remote();
        other.commit_file("b.txt", "b\n", "From a colleague");
        other
            .repository
            .push_branch("origin", "main", "main", false, false)
            .unwrap();
        test.commit_file("c.txt", "c\n", "Mine");

        test.repository.pull(PullMode::Rebase).unwrap();

        assert_eq!(
            test.git(&["rev-list", "--count", "--merges", "HEAD"])
                .trim(),
            "0"
        );
        assert_eq!(branch(&test, "main").ahead, 1);
    }

    #[test]
    fn manages_remotes_and_remote_branches() {
        let test = TestRepository::with_remote();
        test.commit_file("a.txt", "a\n", "First");
        test.repository
            .push_branch("origin", "main", "topic", false, false)
            .unwrap();
        assert_eq!(remote_branches(&test)[0].full_name(), "origin/topic");

        test.repository
            .delete_remote_branch("origin", "topic")
            .unwrap();
        assert!(remote_branches(&test).is_empty());

        test.repository.rename_remote("origin", "upstream").unwrap();
        test.repository
            .set_remote_url("upstream", "/somewhere/else")
            .unwrap();
        test.repository.add_remote("fork", "/a/fork").unwrap();
        let remotes = test.repository.remotes().unwrap();
        assert_eq!(remotes.len(), 2);
        assert!(
            remotes
                .iter()
                .any(|remote| remote.name == "upstream" && remote.url == "/somewhere/else")
        );

        test.repository.remove_remote("fork").unwrap();
        assert_eq!(test.repository.remotes().unwrap().len(), 1);
    }

    #[test]
    fn pushes_where_git_itself_would_push() {
        let test = TestRepository::with_remote();
        test.git(&["config", "push.default", "simple"]);
        test.commit_file("a.txt", "a\n", "First");
        assert_eq!(test.repository.push_destination("main").unwrap(), None);
        test.repository
            .push_branch("origin", "main", "main", true, false)
            .unwrap();
        assert_eq!(
            test.repository.push_destination("main").unwrap(),
            Some(("origin".to_string(), "main".to_string()))
        );

        test.git(&["remote", "add", "fork", "/somewhere/fork.git"]);
        test.git(&["config", "branch.main.pushRemote", "fork"]);
        assert_eq!(
            test.repository.push_destination("main").unwrap(),
            Some(("fork".to_string(), "main".to_string()))
        );
        test.git(&["config", "--unset", "branch.main.pushRemote"]);
        test.git(&["config", "remote.pushDefault", "fork"]);
        assert_eq!(
            test.repository.push_destination("main").unwrap(),
            Some(("fork".to_string(), "main".to_string()))
        );
    }

    #[test]
    fn pushes_to_the_chosen_upstream_with_another_name_before_and_after_it_exists() {
        let test = TestRepository::with_remote();
        test.git(&["config", "push.default", "simple"]);
        test.commit_file("a.txt", "a\n", "First");
        test.repository
            .create_branch("topic2", "HEAD", true)
            .unwrap();
        test.repository
            .set_upstream_branch("topic2", "origin", "topic-remote")
            .unwrap();
        let upstream = Some(("origin".to_string(), "topic-remote".to_string()));
        assert_eq!(
            test.repository.push_destination("topic2").unwrap(),
            upstream
        );

        test.repository
            .push_branch("origin", "topic2", "topic-remote", false, false)
            .unwrap();

        let pushed = test.repository.resolve("topic2").unwrap();
        assert_eq!(remote_tip(&test, "topic-remote"), pushed);
        assert_eq!(remote_tip(&test, "topic2"), "");
        let topic2 = branch(&test, "topic2");
        assert_eq!(topic2.upstream.as_deref(), Some("origin/topic-remote"));
        assert_eq!((topic2.ahead, topic2.upstream_gone), (0, false));
        test.commit_file("b.txt", "b\n", "Second");
        assert_eq!(
            test.repository.push_destination("topic2").unwrap(),
            upstream
        );
    }

    #[test]
    fn pushes_to_the_chosen_upstream_of_a_clone_that_fetches_only_some_branches() {
        let test = TestRepository::with_remote();
        test.git(&["config", "push.default", "simple"]);
        test.git(&[
            "config",
            "remote.origin.fetch",
            "+refs/heads/main:refs/remotes/origin/main",
        ]);
        test.commit_file("a.txt", "a\n", "First");
        test.repository
            .create_branch("topic2", "HEAD", true)
            .unwrap();
        test.repository
            .set_upstream_branch("topic2", "origin", "topic-remote")
            .unwrap();
        let upstream = Some(("origin".to_string(), "topic-remote".to_string()));
        assert_eq!(
            test.repository.push_destination("topic2").unwrap(),
            upstream
        );

        test.repository
            .push_branch("origin", "topic2", "topic-remote", false, false)
            .unwrap();

        let pushed = test.repository.resolve("topic2").unwrap();
        assert_eq!(remote_tip(&test, "topic-remote"), pushed);
        assert_eq!(remote_tip(&test, "topic2"), "");
        test.git(&["config", "push.default", "upstream"]);
        assert_eq!(
            test.repository.push_destination("topic2").unwrap(),
            upstream
        );
        test.git(&["config", "push.default", "current"]);
        assert_eq!(
            test.repository.push_destination("topic2").unwrap(),
            Some(("origin".to_string(), "topic2".to_string()))
        );
    }

    #[test]
    fn pushes_to_an_upstream_with_another_name_unless_git_pushes_to_the_same_name() {
        let test = TestRepository::with_remote();
        test.git(&["config", "push.default", "simple"]);
        test.commit_file("a.txt", "a\n", "First");
        test.repository
            .push_branch("origin", "main", "main", true, false)
            .unwrap();
        test.git(&[
            "switch",
            "--quiet",
            "--track",
            "-c",
            "feature",
            "origin/main",
        ]);
        test.commit_file("b.txt", "b\n", "Feature work");
        let upstream = Some(("origin".to_string(), "main".to_string()));

        assert_eq!(
            test.repository.push_destination("feature").unwrap(),
            upstream
        );
        test.git(&["config", "push.default", "upstream"]);
        assert_eq!(
            test.repository.push_destination("feature").unwrap(),
            upstream
        );
        test.git(&["config", "push.default", "current"]);
        assert_eq!(
            test.repository.push_destination("feature").unwrap(),
            Some(("origin".to_string(), "feature".to_string()))
        );
    }

    #[test]
    fn asks_where_to_push_a_branch_that_tracks_a_local_branch() {
        let test = TestRepository::with_remote();
        test.git(&["config", "push.default", "simple"]);
        test.commit_file("a.txt", "a\n", "First");
        test.git(&["switch", "--quiet", "--track", "-c", "feature", "main"]);
        test.commit_file("b.txt", "b\n", "Feature");

        assert_eq!(test.repository.push_destination("feature").unwrap(), None);
        test.git(&["config", "push.default", "current"]);
        assert_eq!(test.repository.push_destination("feature").unwrap(), None);

        test.git(&["config", "branch.feature.pushRemote", "origin"]);
        assert_eq!(
            test.repository.push_destination("feature").unwrap(),
            Some(("origin".to_string(), "feature".to_string()))
        );
    }

    #[test]
    fn refuses_a_forced_push_over_commits_never_seen_locally() {
        let test = TestRepository::with_remote();
        test.commit_file("a.txt", "a\n", "First");
        test.repository
            .push_branch("origin", "main", "main", true, false)
            .unwrap();
        let colleague = test.clone_remote();
        let shared = colleague.commit_file("a.txt", "colleague\n", "Colleague work");
        colleague.git(&["push", "--quiet", "origin", "main"]);
        test.git(&["commit", "--quiet", "--amend", "-m", "Mine"]);
        test.repository.fetch_all().unwrap();

        let refused = test
            .repository
            .push_branch("origin", "main", "main", false, true)
            .unwrap_err();
        assert_eq!(
            refused.to_string(),
            "origin/main has commits that main never had, pull them before forcing the push"
        );
        assert_eq!(test.repository.resolve("origin/main").unwrap(), shared);
    }

    #[test]
    fn sets_the_upstream_while_forcing_a_push() {
        let test = TestRepository::with_remote();
        test.commit_file("a.txt", "a\n", "First");
        test.repository
            .push_branch("origin", "main", "fix", false, false)
            .unwrap();
        test.git(&["switch", "--quiet", "--no-track", "-c", "fix"]);
        test.git(&["commit", "--quiet", "--amend", "-m", "First, reworded"]);
        assert!(
            test.repository
                .push_branch("origin", "fix", "fix", true, false)
                .is_err()
        );

        test.repository
            .push_branch("origin", "fix", "fix", true, true)
            .unwrap();

        assert_eq!(branch(&test, "fix").upstream.as_deref(), Some("origin/fix"));
        assert_eq!(branch(&test, "fix").ahead, 0);
    }

    fn remote_tip(test: &TestRepository, branch: &str) -> String {
        let listed = test.git(&["ls-remote", "origin", &format!("refs/heads/{branch}")]);
        listed
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .to_string()
    }

    #[test]
    fn forces_a_rewritten_branch_onto_a_remote_branch_with_another_name() {
        let test = TestRepository::with_remote();
        test.commit_file("a.txt", "a\n", "First");
        test.git(&["switch", "--quiet", "-c", "fix"]);
        test.repository
            .push_branch("origin", "fix", "feature/JIRA-1", true, false)
            .unwrap();
        test.git(&["commit", "--quiet", "--amend", "-m", "First, reworded"]);

        test.repository
            .push_branch("origin", "fix", "feature/JIRA-1", false, true)
            .unwrap();

        let rewritten = test.repository.resolve("fix").unwrap();
        assert_eq!(remote_tip(&test, "feature/JIRA-1"), rewritten);
        assert_eq!(branch(&test, "fix").ahead, 0);
    }

    #[test]
    fn refuses_to_force_a_branch_over_remote_commits_it_never_had() {
        let test = TestRepository::with_remote();
        let first = test.commit_file("a.txt", "a\n", "First");
        test.repository
            .push_branch("origin", "main", "main", true, false)
            .unwrap();
        let colleague = test.clone_remote();
        let shared = colleague.commit_file("b.txt", "b\n", "Colleague work");
        colleague.git(&["push", "--quiet", "origin", "main"]);
        test.repository.pull(PullMode::FastForwardOnly).unwrap();
        test.git(&["switch", "--quiet", "-c", "feature", &first]);
        test.commit_file("c.txt", "c\n", "Feature");

        assert!(
            test.repository
                .push_branch("origin", "feature", "main", false, true)
                .is_err()
        );
        assert_eq!(remote_tip(&test, "main"), shared);
    }
}
