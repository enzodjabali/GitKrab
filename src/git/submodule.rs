use super::error::GitResult;
use super::repository::Repository;

const MODULES_FILE: &str = ".gitmodules";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubmoduleState {
    Uninitialized,
    UpToDate,
    OutOfDate,
    Conflicted,
}

impl SubmoduleState {
    pub fn label(&self) -> Option<&'static str> {
        match self {
            SubmoduleState::Uninitialized => Some("not initialized"),
            SubmoduleState::UpToDate => None,
            SubmoduleState::OutOfDate => Some("out of date"),
            SubmoduleState::Conflicted => Some("conflicted"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Submodule {
    pub path: String,
    pub commit: String,
    pub state: SubmoduleState,
}

impl Repository {
    pub fn submodules(&self) -> GitResult<Vec<Submodule>> {
        if !self.root().join(MODULES_FILE).exists() {
            return Ok(Vec::new());
        }
        let output = self.git().args(["submodule", "status"]).text()?;
        Ok(parse_submodules(&output))
    }

    pub fn update_submodules(&self, path: Option<&str>) -> GitResult<()> {
        let command = self
            .git()
            .args(["submodule", "update", "--init", "--recursive"]);
        match path {
            Some(path) => command.literal_paths([path]).run(),
            None => command.run(),
        }
    }
}

fn parse_submodules(output: &str) -> Vec<Submodule> {
    output.lines().filter_map(parse_submodule).collect()
}

fn parse_submodule(line: &str) -> Option<Submodule> {
    let state = match line.chars().next()? {
        '-' => SubmoduleState::Uninitialized,
        '+' => SubmoduleState::OutOfDate,
        'U' => SubmoduleState::Conflicted,
        _ => SubmoduleState::UpToDate,
    };
    let (commit, rest) = line.get(1..)?.split_once(' ')?;
    let path = match rest.rsplit_once(" (") {
        Some((path, description)) if description.ends_with(')') => path,
        _ => rest,
    };
    Some(Submodule {
        path: path.to_string(),
        commit: commit.to_string(),
        state,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::test_support::TestRepository;

    #[test]
    fn parses_every_submodule_state() {
        let output = " 1111111111111111111111111111111111111111 libs/core (v1.2.0)\n\
                      -2222222222222222222222222222222222222222 libs/not ready\n\
                      +3333333333333333333333333333333333333333 vendor/tool (heads/main-3-gabc)\n\
                      U4444444444444444444444444444444444444444 vendor/broken\n";

        let submodules = parse_submodules(output);

        let summary: Vec<(&str, SubmoduleState)> = submodules
            .iter()
            .map(|submodule| (submodule.path.as_str(), submodule.state))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("libs/core", SubmoduleState::UpToDate),
                ("libs/not ready", SubmoduleState::Uninitialized),
                ("vendor/tool", SubmoduleState::OutOfDate),
                ("vendor/broken", SubmoduleState::Conflicted),
            ]
        );
        assert_eq!(
            submodules[0].commit,
            "1111111111111111111111111111111111111111"
        );
    }

    #[test]
    fn lists_and_updates_the_submodules_of_a_repository() {
        let dependency = TestRepository::new();
        let tip = dependency.commit_file("lib.txt", "library\n", "Add the library");
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        assert!(test.repository.submodules().unwrap().is_empty());

        let url = dependency.repository.root().display().to_string();
        test.git(&[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "--quiet",
            &url,
            "libs/dep",
        ]);
        test.git(&["commit", "--quiet", "-m", "Add the dependency"]);

        let submodules = test.repository.submodules().unwrap();
        assert_eq!(submodules.len(), 1);
        assert_eq!(submodules[0].path, "libs/dep");
        assert_eq!(submodules[0].commit, tip);
        assert_eq!(submodules[0].state, SubmoduleState::UpToDate);

        test.git(&["submodule", "deinit", "--quiet", "--force", "libs/dep"]);
        assert_eq!(
            test.repository.submodules().unwrap()[0].state,
            SubmoduleState::Uninitialized
        );

        test.repository.update_submodules(Some("libs/dep")).unwrap();
        assert_eq!(
            test.repository.submodules().unwrap()[0].state,
            SubmoduleState::UpToDate
        );
        assert_eq!(test.read("libs/dep/lib.txt"), "library\n");
    }

    #[test]
    fn updates_only_the_named_submodule() {
        let dependency = TestRepository::new();
        dependency.commit_file("lib.txt", "library\n", "Add the library");
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        let url = dependency.repository.root().display().to_string();
        for path in ["libs/dep[1]", "libs/dep1"] {
            test.git(&[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                "--quiet",
                &url,
                path,
            ]);
        }
        test.git(&["commit", "--quiet", "-m", "Add the dependencies"]);
        test.git(&["submodule", "deinit", "--quiet", "--force", "--all"]);

        test.repository
            .update_submodules(Some("libs/dep[1]"))
            .unwrap();

        let states: Vec<(String, SubmoduleState)> = test
            .repository
            .submodules()
            .unwrap()
            .into_iter()
            .map(|submodule| (submodule.path, submodule.state))
            .collect();
        assert_eq!(
            states,
            vec![
                ("libs/dep1".to_string(), SubmoduleState::Uninitialized),
                ("libs/dep[1]".to_string(), SubmoduleState::UpToDate),
            ]
        );
    }
}
