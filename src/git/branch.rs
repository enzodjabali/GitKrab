use super::error::{GitError, GitResult};
use super::model::RemoteBranch;
use super::remote::subsection;
use super::repository::Repository;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResetMode {
    Soft,
    Mixed,
    Hard,
}

impl ResetMode {
    fn flag(&self) -> &'static str {
        match self {
            ResetMode::Soft => "--soft",
            ResetMode::Mixed => "--mixed",
            ResetMode::Hard => "--hard",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BranchMove {
    pub from: String,
    pub to: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RemoteBranchCheckout {
    pub switched: bool,
    pub fast_forward: Option<BranchMove>,
    pub ahead: usize,
    pub behind: usize,
}

impl Repository {
    pub fn resolve(&self, revision: &str) -> GitResult<String> {
        let id = self
            .git()
            .args(["rev-parse", "--verify", "--quiet"])
            .arg(format!("{revision}^{{commit}}"))
            .text()?;
        Ok(id.trim().to_string())
    }

    pub fn head_id(&self) -> Option<String> {
        self.resolve("HEAD").ok()
    }

    pub fn current_branch(&self) -> Option<String> {
        self.git()
            .args(["symbolic-ref", "--quiet", "HEAD"])
            .text()
            .ok()?
            .trim()
            .strip_prefix("refs/heads/")
            .filter(|name| !name.is_empty())
            .map(str::to_string)
    }

    pub fn reset_keeping_changes(&self, commit: &str) -> GitResult<()> {
        self.git()
            .args(["reset", "--quiet", "--keep", commit, "--"])
            .run()
    }

    pub fn switch_keeping_changes(&self, branch: Option<&str>, commit: &str) -> GitResult<()> {
        let Some(branch) = branch else {
            return self.checkout_detached(commit);
        };
        self.ensure_no_pending_operation()?;
        self.git()
            .args(["checkout", "--quiet", "-B", branch, commit, "--"])
            .run()
    }

    pub fn checkout(&self, reference: &str) -> GitResult<()> {
        self.ensure_no_pending_operation()?;
        self.git()
            .args(["checkout", "--quiet", reference, "--"])
            .run()
    }

    pub fn checkout_detached(&self, commit: &str) -> GitResult<()> {
        self.ensure_no_pending_operation()?;
        self.git()
            .args(["checkout", "--quiet", "--detach", commit, "--"])
            .run()
    }

    fn ensure_no_pending_operation(&self) -> GitResult<()> {
        match self.pending_operation() {
            Some(operation) => Err(GitError::Io(format!(
                "{} is in progress, continue or abort it before checking out",
                operation.label()
            ))),
            None => Ok(()),
        }
    }

    pub fn checkout_remote_branch(&self, branch: &RemoteBranch) -> GitResult<RemoteBranchCheckout> {
        let Ok(local) = self.branch_tip(&branch.name) else {
            self.ensure_no_pending_operation()?;
            self.git()
                .args(["checkout", "--quiet", "-b", &branch.name, "--track"])
                .arg(branch.full_name())
                .run()?;
            return Ok(RemoteBranchCheckout {
                switched: true,
                ..RemoteBranchCheckout::default()
            });
        };
        let remote = self.resolve(&branch.reference())?;
        let (ahead, behind) = self.divergence(&local, &remote)?;
        let switched = self.current_branch().as_deref() != Some(branch.name.as_str());
        let fast_forward = (ahead == 0 && behind > 0).then_some(BranchMove {
            from: local,
            to: remote,
        });
        match (&fast_forward, switched) {
            (Some(moved), true) => self.switch_keeping_changes(Some(&branch.name), &moved.to)?,
            (Some(moved), false) => {
                self.ensure_no_pending_operation()?;
                self.fast_forward(&moved.to)?;
            }
            (None, true) => self.checkout(&branch.name)?,
            (None, false) => {}
        }
        Ok(RemoteBranchCheckout {
            switched,
            behind: if fast_forward.is_some() { 0 } else { behind },
            fast_forward,
            ahead,
        })
    }

    pub fn divergence(&self, local: &str, remote: &str) -> GitResult<(usize, usize)> {
        let output = self
            .git()
            .args(["rev-list", "--left-right", "--count"])
            .arg(format!("{local}...{remote}"))
            .text()?;
        let counts: Vec<usize> = output
            .split_whitespace()
            .filter_map(|count| count.parse().ok())
            .collect();
        match counts[..] {
            [ahead, behind] => Ok((ahead, behind)),
            _ => Err(GitError::Io(format!(
                "Unexpected commit counts from git: {}",
                output.trim()
            ))),
        }
    }

    pub fn move_branch(&self, name: &str, target: &str, expected: &str) -> GitResult<()> {
        self.git()
            .args(["update-ref", "--"])
            .arg(format!("refs/heads/{name}"))
            .args([target, expected])
            .run()
    }

    pub fn create_branch(&self, name: &str, start_point: &str, checkout: bool) -> GitResult<()> {
        if checkout {
            self.ensure_no_pending_operation()?;
            self.git()
                .args(["checkout", "--quiet", "-b", name, start_point, "--"])
                .run()
        } else {
            self.git().args(["branch", "--", name, start_point]).run()
        }
    }

    pub fn rename_branch(&self, old_name: &str, new_name: &str) -> GitResult<()> {
        self.git()
            .args(["branch", "--move", "--", old_name, new_name])
            .run()
    }

    pub fn branch_tip(&self, name: &str) -> GitResult<String> {
        self.resolve(&format!("refs/heads/{name}"))
    }

    pub fn delete_branch(&self, name: &str, force: bool) -> GitResult<()> {
        let flag = if force { "-D" } else { "-d" };
        self.git().args(["branch", flag, "--", name]).run()
    }

    pub fn set_upstream(&self, branch: &str, upstream: &str) -> GitResult<()> {
        self.git()
            .arg("branch")
            .arg(format!("--set-upstream-to={upstream}"))
            .arg(branch)
            .run()
    }

    pub fn set_upstream_branch(
        &self,
        branch: &str,
        remote: &str,
        remote_branch: &str,
    ) -> GitResult<()> {
        let tracking = format!("refs/remotes/{remote}/{remote_branch}");
        let is_fetched = self
            .git()
            .args(["show-ref", "--verify", "--quiet"])
            .arg(&tracking)
            .run()
            .is_ok();
        if is_fetched {
            return self.set_upstream(branch, &tracking);
        }
        self.git()
            .arg("config")
            .arg(format!("branch.{branch}.remote"))
            .arg(remote)
            .run()?;
        self.git()
            .arg("config")
            .arg(format!("branch.{branch}.merge"))
            .arg(format!("refs/heads/{remote_branch}"))
            .run()
    }

    pub fn branch_settings(&self, branch: &str) -> GitResult<Vec<(String, String)>> {
        let mut settings = self.local_settings(r"^branch\.")?;
        settings.retain(|(key, _)| subsection(key, "branch") == Some(branch));
        Ok(settings)
    }

    pub fn fast_forward(&self, reference: &str) -> GitResult<()> {
        let commit = self.resolve(reference)?;
        self.git()
            .args(["merge", "--quiet", "--ff-only", &commit])
            .run()
    }

    pub fn merge(&self, reference: &str) -> GitResult<()> {
        let strategy = if self.head_id().is_some() {
            "--no-ff"
        } else {
            "--ff"
        };
        let name = self.shortest_unambiguous_name(reference);
        self.git()
            .args(["merge", "--no-edit", strategy, &name])
            .run()
    }

    fn shortest_unambiguous_name(&self, reference: &str) -> String {
        if !reference.starts_with("refs/") {
            return reference.to_string();
        }
        self.git()
            .args(["rev-parse", "--abbrev-ref=strict", reference])
            .text()
            .map(|name| name.trim().to_string())
            .ok()
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| reference.to_string())
    }

    pub fn rebase(&self, onto: &str) -> GitResult<()> {
        self.git().args(["rebase", onto]).run()
    }

    pub fn rebase_branch(&self, branch: &str, onto: &str) -> GitResult<()> {
        self.git().args(["rebase", onto, branch]).run()
    }

    pub fn cherry_pick(&self, commit: &str) -> GitResult<()> {
        self.git()
            .arg("cherry-pick")
            .args(self.mainline_arguments(commit))
            .arg(commit)
            .run()
    }

    pub fn revert(&self, commit: &str) -> GitResult<()> {
        self.git()
            .args(["revert", "--no-edit"])
            .args(self.mainline_arguments(commit))
            .arg(commit)
            .run()
    }

    fn mainline_arguments(&self, commit: &str) -> &'static [&'static str] {
        let is_merge = self
            .git()
            .args(["rev-parse", "--verify", "--quiet"])
            .arg(format!("{commit}^2"))
            .run()
            .is_ok();
        if is_merge { &["--mainline", "1"] } else { &[] }
    }

    pub fn reset(&self, commit: &str, mode: ResetMode) -> GitResult<()> {
        self.git()
            .args(["reset", "--quiet", mode.flag(), commit, "--"])
            .run()
    }

    pub fn undo_last_commit(&self) -> GitResult<()> {
        if self.resolve("HEAD~1").is_ok() {
            self.reset("HEAD~1", ResetMode::Soft)
        } else {
            self.git().args(["update-ref", "-d", "HEAD"]).run()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::Head;
    use crate::git::test_support::TestRepository;

    fn head(test: &TestRepository) -> Head {
        test.repository.status().unwrap().head
    }

    fn branch_names(test: &TestRepository) -> Vec<String> {
        let remotes = test.repository.remotes().unwrap();
        let references = test.repository.references(&remotes).unwrap();
        references
            .branches
            .into_iter()
            .map(|branch| branch.name)
            .collect()
    }

    #[test]
    fn creates_checks_out_renames_and_deletes_branches() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "a\n", "First");
        test.commit_file("a.txt", "b\n", "Second");

        test.repository
            .create_branch("feature/one", "HEAD", true)
            .unwrap();
        assert_eq!(head(&test), Head::Branch("feature/one".to_string()));

        test.repository.create_branch("old", &first, false).unwrap();
        assert_eq!(head(&test), Head::Branch("feature/one".to_string()));
        assert_eq!(test.repository.resolve("old").unwrap(), first);

        test.repository.rename_branch("old", "older").unwrap();
        test.repository.checkout("main").unwrap();
        test.repository.delete_branch("older", true).unwrap();
        assert_eq!(branch_names(&test), vec!["feature/one", "main"]);

        test.repository.checkout_detached(&first).unwrap();
        assert_eq!(head(&test), Head::Detached(first));
    }

    fn published_main() -> (TestRepository, String) {
        let test = TestRepository::with_remote();
        let first = test.commit_file("a.txt", "a\n", "First");
        test.repository
            .push_branch("origin", "main", "main", true, false)
            .unwrap();
        (test, first)
    }

    fn push_from_elsewhere(test: &TestRepository, path: &str, content: &str) -> String {
        let elsewhere = test.clone_remote();
        let tip = elsewhere.commit_file(path, content, "Pushed from elsewhere");
        elsewhere
            .repository
            .push_branch("origin", "main", "main", false, false)
            .unwrap();
        test.repository.fetch_all().unwrap();
        tip
    }

    fn origin_main(test: &TestRepository) -> RemoteBranch {
        RemoteBranch {
            remote: "origin".to_string(),
            name: "main".to_string(),
            target: test.repository.resolve("refs/remotes/origin/main").unwrap(),
        }
    }

    fn upstream_of(test: &TestRepository, branch: &str) -> String {
        test.git(&[
            "for-each-ref",
            "--format=%(upstream:short)",
            &format!("refs/heads/{branch}"),
        ])
        .trim()
        .to_string()
    }

    #[test]
    fn fast_forwards_the_checked_out_branch_to_its_remote_branch() {
        let (test, first) = published_main();
        let tip = push_from_elsewhere(&test, "b.txt", "b\n");

        let checkout = test
            .repository
            .checkout_remote_branch(&origin_main(&test))
            .unwrap();

        assert_eq!(
            checkout,
            RemoteBranchCheckout {
                switched: false,
                fast_forward: Some(BranchMove {
                    from: first,
                    to: tip.clone(),
                }),
                ahead: 0,
                behind: 0,
            }
        );
        assert_eq!(head(&test), Head::Branch("main".to_string()));
        assert_eq!(test.repository.head_id(), Some(tip));
        assert_eq!(test.read("b.txt"), "b\n");
    }

    #[test]
    fn checks_out_and_fast_forwards_a_branch_that_is_behind_its_remote_branch() {
        let (test, first) = published_main();
        test.repository
            .create_branch("feature", "HEAD", true)
            .unwrap();
        let tip = push_from_elsewhere(&test, "b.txt", "b\n");

        let checkout = test
            .repository
            .checkout_remote_branch(&origin_main(&test))
            .unwrap();

        assert!(checkout.switched);
        assert_eq!(
            checkout.fast_forward,
            Some(BranchMove {
                from: first,
                to: tip.clone(),
            })
        );
        assert_eq!((checkout.ahead, checkout.behind), (0, 0));
        assert_eq!(head(&test), Head::Branch("main".to_string()));
        assert_eq!(test.repository.branch_tip("main").unwrap(), tip);
        assert_eq!(upstream_of(&test, "main"), "origin/main");
        assert_eq!(test.read("b.txt"), "b\n");
    }

    #[test]
    fn checks_out_a_branch_that_diverged_from_its_remote_branch_without_moving_it() {
        let (test, _) = published_main();
        push_from_elsewhere(&test, "b.txt", "b\n");
        let local = test.commit_file("c.txt", "c\n", "Local work");
        test.repository
            .create_branch("feature", "HEAD", true)
            .unwrap();

        let checkout = test
            .repository
            .checkout_remote_branch(&origin_main(&test))
            .unwrap();

        assert_eq!(
            checkout,
            RemoteBranchCheckout {
                switched: true,
                fast_forward: None,
                ahead: 1,
                behind: 1,
            }
        );
        assert_eq!(head(&test), Head::Branch("main".to_string()));
        assert_eq!(test.repository.head_id(), Some(local));
    }

    #[test]
    fn checks_out_a_branch_that_is_ahead_of_its_remote_branch_without_moving_it() {
        let (test, _) = published_main();
        test.commit_file("b.txt", "b\n", "Local work");
        let local = test.commit_file("c.txt", "c\n", "More local work");
        test.repository
            .create_branch("feature", "HEAD~2", true)
            .unwrap();

        let checkout = test
            .repository
            .checkout_remote_branch(&origin_main(&test))
            .unwrap();

        assert_eq!(
            checkout,
            RemoteBranchCheckout {
                switched: true,
                fast_forward: None,
                ahead: 2,
                behind: 0,
            }
        );
        assert_eq!(head(&test), Head::Branch("main".to_string()));
        assert_eq!(test.repository.head_id(), Some(local));
    }

    #[test]
    fn leaves_a_checked_out_branch_that_matches_its_remote_branch_alone() {
        let (test, first) = published_main();
        test.git(&["tag", "main"]);

        let checkout = test
            .repository
            .checkout_remote_branch(&origin_main(&test))
            .unwrap();

        assert_eq!(checkout, RemoteBranchCheckout::default());
        assert_eq!(head(&test), Head::Branch("main".to_string()));
        assert_eq!(test.repository.head_id(), Some(first));
    }

    #[test]
    fn checks_out_a_branch_named_like_a_tag_that_matches_its_remote_branch() {
        let (test, first) = published_main();
        test.git(&["tag", "main"]);
        test.repository
            .create_branch("feature", "HEAD", true)
            .unwrap();
        test.commit_file("b.txt", "b\n", "Feature work");

        let checkout = test
            .repository
            .checkout_remote_branch(&origin_main(&test))
            .unwrap();

        assert!(checkout.switched);
        assert_eq!(checkout.fast_forward, None);
        assert_eq!(head(&test), Head::Branch("main".to_string()));
        assert_eq!(test.repository.head_id(), Some(first));
    }

    #[test]
    fn creates_a_tracking_branch_when_no_local_branch_has_the_remote_branch_name() {
        let (test, _) = published_main();
        test.repository.create_branch("dev", "HEAD", true).unwrap();
        let tip = test.commit_file("b.txt", "b\n", "Dev work");
        test.repository
            .push_branch("origin", "dev", "dev", false, false)
            .unwrap();
        test.repository.checkout("main").unwrap();
        test.repository.delete_branch("dev", true).unwrap();
        let origin_dev = RemoteBranch {
            remote: "origin".to_string(),
            name: "dev".to_string(),
            target: tip.clone(),
        };

        let checkout = test.repository.checkout_remote_branch(&origin_dev).unwrap();

        assert_eq!(
            checkout,
            RemoteBranchCheckout {
                switched: true,
                ..RemoteBranchCheckout::default()
            }
        );
        assert_eq!(head(&test), Head::Branch("dev".to_string()));
        assert_eq!(test.repository.head_id(), Some(tip));
        assert_eq!(upstream_of(&test, "dev"), "origin/dev");
    }

    #[test]
    fn refuses_to_fast_forward_over_local_changes_to_the_files_it_brings() {
        let (test, first) = published_main();
        push_from_elsewhere(&test, "a.txt", "remote\n");
        test.write("a.txt", "local\n");

        let refused = test.repository.checkout_remote_branch(&origin_main(&test));

        assert!(
            refused
                .unwrap_err()
                .to_string()
                .contains("would be overwritten")
        );
        assert_eq!(test.repository.head_id(), Some(first.clone()));
        assert_eq!(test.read("a.txt"), "local\n");

        test.repository
            .create_branch("feature", "HEAD", false)
            .unwrap();
        test.git(&["switch", "--quiet", "feature"]);
        let refused = test.repository.checkout_remote_branch(&origin_main(&test));

        assert!(
            refused
                .unwrap_err()
                .to_string()
                .contains("would be overwritten")
        );
        assert_eq!(head(&test), Head::Branch("feature".to_string()));
        assert_eq!(test.repository.branch_tip("main").unwrap(), first);
        assert_eq!(test.read("a.txt"), "local\n");
    }

    #[test]
    fn fast_forwards_while_keeping_unrelated_local_changes() {
        let (test, _) = published_main();
        test.repository
            .create_branch("feature", "HEAD", true)
            .unwrap();
        let tip = push_from_elsewhere(&test, "b.txt", "b\n");
        test.write("a.txt", "local\n");

        test.repository
            .checkout_remote_branch(&origin_main(&test))
            .unwrap();

        assert_eq!(head(&test), Head::Branch("main".to_string()));
        assert_eq!(test.repository.head_id(), Some(tip));
        assert_eq!(test.read("a.txt"), "local\n");
        assert_eq!(test.read("b.txt"), "b\n");
    }

    #[test]
    fn moves_a_branch_only_from_the_expected_commit() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "a\n", "First");
        let second = test.commit_file("a.txt", "b\n", "Second");
        test.repository
            .create_branch("feature", &first, false)
            .unwrap();

        assert!(
            test.repository
                .move_branch("feature", &second, &second)
                .is_err()
        );
        assert_eq!(test.repository.branch_tip("feature").unwrap(), first);

        test.repository
            .move_branch("feature", &second, &first)
            .unwrap();
        assert_eq!(test.repository.branch_tip("feature").unwrap(), second);
    }

    #[test]
    fn merges_with_a_merge_commit_even_when_it_could_fast_forward() {
        let test = TestRepository::with_remote();
        let first = test.commit_file("a.txt", "a\n", "First");
        test.git(&["push", "--quiet", "origin", "main"]);
        test.repository
            .create_branch("feature", "HEAD", true)
            .unwrap();
        let tip = test.commit_file("b.txt", "b\n", "Feature");
        test.git(&["push", "--quiet", "origin", "feature"]);
        test.repository.checkout("main").unwrap();
        let last_message = || test.git(&["log", "-1", "--format=%s"]).trim().to_string();

        test.repository.merge("feature").unwrap();
        assert_ne!(test.repository.head_id(), Some(tip.clone()));
        assert_eq!(test.git(&["rev-parse", "HEAD^2"]).trim(), tip);
        assert_eq!(last_message(), "Merge branch 'feature'");

        test.repository.reset(&first, ResetMode::Hard).unwrap();
        test.repository
            .merge("refs/remotes/origin/feature")
            .unwrap();
        assert_eq!(
            last_message(),
            "Merge remote-tracking branch 'origin/feature'"
        );
    }

    #[test]
    fn merging_into_an_unborn_branch_takes_the_merged_commit() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "a\n", "First");
        test.git(&["checkout", "--quiet", "--orphan", "fresh"]);
        test.git(&["rm", "--quiet", "-r", "--force", "."]);

        test.repository.merge("main").unwrap();

        assert_eq!(test.repository.head_id(), Some(first));
    }

    #[test]
    fn fast_forwards_only_when_the_current_branch_is_behind() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        test.repository
            .create_branch("feature", "HEAD", true)
            .unwrap();
        let tip = test.commit_file("b.txt", "b\n", "Feature");
        test.repository.checkout("main").unwrap();
        test.repository
            .create_tag("1.0.0", "feature", "Release")
            .unwrap();

        test.repository.fast_forward("refs/tags/1.0.0").unwrap();
        assert_eq!(test.repository.head_id(), Some(tip.clone()));
        assert_eq!(head(&test), Head::Branch("main".to_string()));

        test.repository.reset("HEAD~1", ResetMode::Hard).unwrap();
        test.commit_file("c.txt", "c\n", "Main");
        assert!(test.repository.fast_forward("refs/heads/feature").is_err());
        assert_ne!(test.repository.head_id(), Some(tip));
    }

    #[test]
    fn fast_forwards_an_unborn_branch() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "a\n", "First");
        test.git(&["checkout", "--quiet", "--orphan", "fresh"]);
        test.git(&["rm", "--quiet", "-r", "--force", "."]);

        test.repository.fast_forward("refs/heads/main").unwrap();

        assert_eq!(head(&test), Head::Branch("fresh".to_string()));
        assert_eq!(test.repository.head_id(), Some(first));
    }

    #[test]
    fn integrates_a_branch_that_shares_its_name_with_a_tag() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        test.git(&["tag", "release"]);
        test.repository
            .create_branch("release", "HEAD", true)
            .unwrap();
        let release = test.commit_file("b.txt", "b\n", "Release work");
        test.repository
            .create_branch("feature", "main", true)
            .unwrap();
        test.commit_file("c.txt", "c\n", "Feature work");
        test.repository.checkout("main").unwrap();
        test.commit_file("d.txt", "d\n", "Main work");
        let last_message = || test.git(&["log", "-1", "--format=%s"]).trim().to_string();

        test.repository.merge("refs/heads/feature").unwrap();
        assert_eq!(last_message(), "Merge branch 'feature'");
        test.repository.merge("refs/heads/release").unwrap();
        assert_eq!(last_message(), "Merge branch 'heads/release'");
        assert_eq!(test.git(&["rev-parse", "HEAD^2"]).trim(), release);

        test.repository
            .create_branch("from-release", "refs/heads/release", false)
            .unwrap();
        assert_eq!(test.repository.resolve("from-release").unwrap(), release);

        test.repository
            .rebase_branch("feature", "refs/heads/release")
            .unwrap();
        assert_eq!(
            test.git(&["merge-base", "refs/heads/feature", "refs/heads/release"])
                .trim(),
            release
        );
    }

    #[test]
    fn rebases_cherry_picks_and_reverts() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        test.repository
            .create_branch("feature", "HEAD", true)
            .unwrap();
        let picked = test.commit_file("b.txt", "b\n", "Feature");
        test.repository.checkout("main").unwrap();
        test.commit_file("c.txt", "c\n", "Main work");

        test.repository.cherry_pick(&picked).unwrap();
        assert_eq!(test.read("b.txt"), "b\n");

        test.repository.revert("HEAD").unwrap();
        assert!(!test.repository.root().join("b.txt").exists());

        test.repository.checkout("feature").unwrap();
        test.repository.rebase("main").unwrap();
        assert_eq!(
            test.git(&["merge-base", "feature", "main"]).trim(),
            test.repository.resolve("main").unwrap()
        );
    }

    #[test]
    fn cherry_picks_and_reverts_a_merge_commit() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        test.repository
            .create_branch("feature", "HEAD", true)
            .unwrap();
        test.commit_file("b.txt", "b\n", "Feature");
        test.repository.checkout("main").unwrap();
        test.commit_file("c.txt", "c\n", "Main work");
        test.repository.merge("feature").unwrap();
        let merge = test.repository.head_id().unwrap();

        test.repository.revert(&merge).unwrap();
        assert!(!test.repository.root().join("b.txt").exists());
        assert_eq!(test.read("c.txt"), "c\n");

        test.repository
            .create_branch("other", &format!("{merge}~1"), true)
            .unwrap();
        test.repository.cherry_pick(&merge).unwrap();
        assert_eq!(test.read("b.txt"), "b\n");
    }

    #[test]
    fn rebases_a_branch_that_is_not_checked_out() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        test.repository
            .create_branch("feature", "HEAD", true)
            .unwrap();
        test.commit_file("b.txt", "b\n", "Feature");
        test.repository.checkout("main").unwrap();
        let main = test.commit_file("c.txt", "c\n", "Main work");

        test.repository.rebase_branch("feature", "main").unwrap();

        assert_eq!(test.git(&["merge-base", "feature", "main"]).trim(), main);
        assert_eq!(
            test.git(&["rev-parse", "--abbrev-ref", "HEAD"]).trim(),
            "feature"
        );
        assert_eq!(test.read("b.txt"), "b\n");
    }

    #[test]
    fn resets_and_undoes_the_last_commit() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "a\n", "First");
        test.commit_file("a.txt", "b\n", "Second");

        test.repository.undo_last_commit().unwrap();
        assert_eq!(test.repository.head_id(), Some(first.clone()));
        assert_eq!(test.repository.status().unwrap().status.staged.len(), 1);

        test.repository.reset(&first, ResetMode::Hard).unwrap();
        assert_eq!(test.read("a.txt"), "a\n");

        test.repository.undo_last_commit().unwrap();
        assert_eq!(test.repository.head_id(), None);
        assert_eq!(test.repository.status().unwrap().status.staged.len(), 1);
    }
}
