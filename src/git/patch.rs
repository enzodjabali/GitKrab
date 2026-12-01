use std::ops::RangeInclusive;

use super::error::GitResult;
use super::model::{ChangeKind, FileChange};
use super::repository::Repository;

const HUNK_PREFIX: &[u8] = b"@@ ";
const FILE_HEADER_PREFIX: &[u8] = b"diff --git ";
const OLD_FILE_PREFIX: &[u8] = b"--- ";
const RENAME_TO_PREFIX: &[u8] = b"rename to ";
const RENAME_LINE_PREFIXES: [&[u8]; 3] = [b"similarity index ", b"rename from ", RENAME_TO_PREFIX];
const OLD_SIDE_PREFIX: &[u8] = b"a/";
const NEW_SIDE_PREFIX: &[u8] = b"b/";
const QUOTE: &[u8] = b"\"";
const HUNK_CONTEXT_LINES: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PatchTarget {
    Index,
    WorkingTree,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HunkSide {
    Original,
    Modified,
}

impl HunkSide {
    pub fn other(self) -> Self {
        match self {
            HunkSide::Original => HunkSide::Modified,
            HunkSide::Modified => HunkSide::Original,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HunkLine {
    pub original: Option<usize>,
    pub modified: Option<usize>,
}

impl HunkLine {
    pub fn on(&self, side: HunkSide) -> Option<usize> {
        match side {
            HunkSide::Original => self.original,
            HunkSide::Modified => self.modified,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    pub patch: Vec<u8>,
    pub side: HunkSide,
    pub line: usize,
    pub added: usize,
    pub removed: usize,
    pub lines: Vec<HunkLine>,
}

impl Hunk {
    pub fn span(&self, side: HunkSide) -> Option<RangeInclusive<usize>> {
        let mut lines = self.lines.iter().filter_map(|line| line.on(side));
        let first = lines.next()?;
        Some(first..=lines.next_back().unwrap_or(first))
    }
}

impl Repository {
    pub fn working_hunks(&self, change: &FileChange, staged: bool) -> GitResult<Vec<Hunk>> {
        if change.kind == ChangeKind::Untracked {
            return Ok(Vec::new());
        }
        let patch = self.working_file_patch_bytes(change, staged, HUNK_CONTEXT_LINES)?;
        Ok(split_hunks(&patch))
    }

    pub fn apply_patch(&self, patch: &[u8], target: PatchTarget, reverse: bool) -> GitResult<()> {
        let mut command = self.git().args(["apply", "--whitespace=nowarn"]);
        if target == PatchTarget::Index {
            command = command.arg("--cached");
        }
        if reverse {
            command = command.arg("--reverse");
        }
        command.arg("-").input(patch.to_vec()).run()
    }
}

pub fn split_hunks(patch: &[u8]) -> Vec<Hunk> {
    let lines: Vec<&[u8]> = patch.split(|byte| *byte == b'\n').collect();
    let file_headers = lines
        .iter()
        .filter(|line| line.starts_with(FILE_HEADER_PREFIX))
        .count();
    if file_headers > 1 {
        return Vec::new();
    }
    let Some(first_hunk) = lines.iter().position(|line| line.starts_with(HUNK_PREFIX)) else {
        return Vec::new();
    };
    let header = header_for_the_new_path(&lines[..first_hunk]);
    let mut hunks = Vec::new();
    let mut start = first_hunk;
    while start < lines.len() {
        let end = lines[start + 1..]
            .iter()
            .position(|line| line.starts_with(HUNK_PREFIX))
            .map_or(lines.len(), |offset| start + 1 + offset);
        let body: Vec<&[u8]> = lines[start..end]
            .iter()
            .copied()
            .filter(|line| !line.is_empty() || end < lines.len())
            .collect();
        if let Some(hunk) = build_hunk(&header, &body) {
            hunks.push(hunk);
        }
        start = end;
    }
    hunks
}

fn header_for_the_new_path(lines: &[&[u8]]) -> Vec<u8> {
    let Some(name) = lines
        .iter()
        .find_map(|line| line.strip_prefix(RENAME_TO_PREFIX))
    else {
        return lines.join(&b'\n');
    };
    let old_name = side_name(OLD_SIDE_PREFIX, name);
    let new_name = side_name(NEW_SIDE_PREFIX, name);
    let header: Vec<Vec<u8>> = lines
        .iter()
        .filter(|line| {
            !RENAME_LINE_PREFIXES
                .iter()
                .any(|prefix| line.starts_with(prefix))
        })
        .map(|line| {
            if line.starts_with(FILE_HEADER_PREFIX) {
                [FILE_HEADER_PREFIX, &old_name, b" ", &new_name].concat()
            } else if line.starts_with(OLD_FILE_PREFIX) {
                [OLD_FILE_PREFIX, &old_name].concat()
            } else {
                line.to_vec()
            }
        })
        .collect();
    header.join(&b'\n')
}

fn side_name(side: &[u8], name: &[u8]) -> Vec<u8> {
    match name.strip_prefix(QUOTE) {
        Some(quoted) => [QUOTE, side, quoted].concat(),
        None => [side, name].concat(),
    }
}

fn build_hunk(header: &[u8], lines: &[&[u8]]) -> Option<Hunk> {
    let (old_start, new_start) = parse_hunk_header(lines.first()?)?;
    let mut old_line = old_start;
    let mut new_line = new_start;
    let mut last_added = None;
    let mut last_removed = None;
    let mut added = 0;
    let mut removed = 0;
    let mut hunk_lines = Vec::new();
    for line in &lines[1..] {
        match line.first() {
            Some(b'+') => {
                hunk_lines.push(HunkLine {
                    original: None,
                    modified: Some(new_line),
                });
                last_added = Some(new_line);
                new_line += 1;
                added += 1;
            }
            Some(b'-') => {
                hunk_lines.push(HunkLine {
                    original: Some(old_line),
                    modified: None,
                });
                last_removed = Some(old_line);
                old_line += 1;
                removed += 1;
            }
            Some(b'\\') => {}
            _ => {
                hunk_lines.push(HunkLine {
                    original: Some(old_line),
                    modified: Some(new_line),
                });
                old_line += 1;
                new_line += 1;
            }
        }
    }
    let (side, line) = match (last_added, last_removed) {
        (Some(line), _) => (HunkSide::Modified, line),
        (None, Some(line)) => (HunkSide::Original, line),
        (None, None) => return None,
    };
    let mut patch = header.to_vec();
    patch.push(b'\n');
    patch.extend(lines.join(&b'\n'));
    patch.push(b'\n');
    Some(Hunk {
        patch,
        side,
        line,
        added,
        removed,
        lines: hunk_lines,
    })
}

fn parse_hunk_header(header: &[u8]) -> Option<(usize, usize)> {
    let mut ranges = header
        .strip_prefix(HUNK_PREFIX)?
        .split(|byte| *byte == b' ')
        .map(|range| std::str::from_utf8(range).ok());
    let start_of = |range: &str, sign: char| -> Option<usize> {
        range.strip_prefix(sign)?.split(',').next()?.parse().ok()
    };
    let old_start = start_of(ranges.next()??, '-')?;
    let new_start = start_of(ranges.next()??, '+')?;
    Some((old_start, new_start))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::test_support::TestRepository;

    const PATCH: &str = "diff --git a/file.txt b/file.txt\nindex 111..222 100644\n--- a/file.txt\n+++ b/file.txt\n@@ -1,4 +1,4 @@\n one\n-two\n+2\n three\n four\n@@ -10,3 +10,2 @@ context\n ten\n-eleven\n twelve\n";

    fn text(patch: &[u8]) -> String {
        String::from_utf8(patch.to_vec()).unwrap()
    }

    #[test]
    fn splits_a_patch_into_hunks_that_apply_alone() {
        let hunks = split_hunks(PATCH.as_bytes());

        assert_eq!(hunks.len(), 2);
        assert!(text(&hunks[0].patch).starts_with("diff --git a/file.txt b/file.txt\n"));
        assert!(
            text(&hunks[0].patch).ends_with("@@ -1,4 +1,4 @@\n one\n-two\n+2\n three\n four\n")
        );
        assert_eq!((hunks[0].side, hunks[0].line), (HunkSide::Modified, 2));
        assert_eq!((hunks[0].added, hunks[0].removed), (1, 1));
        assert!(
            text(&hunks[1].patch).contains("@@ -10,3 +10,2 @@ context\n ten\n-eleven\n twelve\n")
        );
        assert_eq!((hunks[1].side, hunks[1].line), (HunkSide::Original, 11));
        assert!(!text(&hunks[1].patch).contains("-two"));
    }

    #[test]
    fn numbers_the_lines_of_each_hunk_on_both_sides() {
        let hunks = split_hunks(PATCH.as_bytes());
        let line = |original, modified| HunkLine { original, modified };

        assert_eq!(
            hunks[0].lines,
            vec![
                line(Some(1), Some(1)),
                line(Some(2), None),
                line(None, Some(2)),
                line(Some(3), Some(3)),
                line(Some(4), Some(4)),
            ]
        );
        assert_eq!(hunks[1].span(HunkSide::Original), Some(10..=12));
        assert_eq!(hunks[1].span(HunkSide::Modified), Some(10..=11));
        let added_file =
            split_hunks(b"--- /dev/null\n+++ b/new.txt\n@@ -0,0 +1,2 @@\n+one\n+two\n");
        assert_eq!(added_file[0].span(HunkSide::Original), None);
        assert_eq!(added_file[0].span(HunkSide::Modified), Some(1..=2));
    }

    #[test]
    fn ignores_patches_without_hunks() {
        assert!(split_hunks(b"").is_empty());
        assert!(split_hunks(b"diff --git a/a b/a\nBinary files a/a and b/a differ\n").is_empty());
    }

    #[test]
    fn offers_no_hunks_when_the_patch_covers_the_file_twice() {
        let patch = "diff --git a/link b/link\ndeleted file mode 120000\nindex 4cbb553..0000000\n--- a/link\n+++ /dev/null\n@@ -1 +0,0 @@\n-target.txt\n\\ No newline at end of file\ndiff --git a/link b/link\nnew file mode 100644\nindex 0000000..f384549\n--- /dev/null\n+++ b/link\n@@ -0,0 +1,2 @@\n+one\n+two\n";

        assert!(split_hunks(patch.as_bytes()).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn offers_no_hunks_for_a_link_replaced_by_a_file() {
        let test = TestRepository::new();
        let link = test.repository.root().join("link");
        test.write("target.txt", "target\n");
        std::os::unix::fs::symlink("target.txt", &link).unwrap();
        test.git(&["add", "--all"]);
        test.git(&["commit", "--quiet", "--message", "First"]);
        std::fs::remove_file(&link).unwrap();
        test.write("link", "one\ntwo\nthree\nfour\n");
        let unstaged = test.repository.status().unwrap().status.unstaged[0].clone();
        assert_eq!(unstaged.kind, ChangeKind::TypeChanged);

        assert!(
            test.repository
                .working_hunks(&unstaged, false)
                .unwrap()
                .is_empty()
        );
        test.repository.stage(&["link".to_string()]).unwrap();
        let staged = test.repository.status().unwrap().status.staged[0].clone();
        assert!(
            test.repository
                .working_hunks(&staged, true)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn stages_a_hunk_with_bytes_that_are_not_utf8() {
        let test = TestRepository::new();
        let mut original = b"title=Menu\nopen=Ouvrir\n".to_vec();
        test.commit_file("messages.properties", "title=Menu\nopen=Ouvrir\n", "First");
        original.extend_from_slice(b"close=Ferm\xe9\n");
        std::fs::write(
            test.repository.root().join("messages.properties"),
            &original,
        )
        .unwrap();
        let change = test.repository.status().unwrap().status.unstaged[0].clone();
        let hunks = test.repository.working_hunks(&change, false).unwrap();

        test.repository
            .apply_patch(&hunks[0].patch, PatchTarget::Index, false)
            .unwrap();

        let staged = test
            .repository
            .git()
            .args(["show", ":messages.properties"])
            .output()
            .unwrap();
        assert_eq!(staged, original);
        assert!(test.repository.status().unwrap().status.unstaged.is_empty());
    }

    fn numbered_lines(changed: &[usize]) -> String {
        (1..=30)
            .map(|line| {
                if changed.contains(&line) {
                    format!("line {line} changed\n")
                } else {
                    format!("line {line}\n")
                }
            })
            .collect()
    }

    fn repository_with_two_hunks() -> (TestRepository, FileChange) {
        let test = TestRepository::new();
        test.commit_file("file.txt", &numbered_lines(&[]), "First");
        test.write("file.txt", &numbered_lines(&[2, 25]));
        let change = test.repository.status().unwrap().status.unstaged[0].clone();
        (test, change)
    }

    #[test]
    fn stages_and_unstages_a_single_hunk() {
        let (test, change) = repository_with_two_hunks();
        let hunks = test.repository.working_hunks(&change, false).unwrap();
        assert_eq!(hunks.len(), 2);

        test.repository
            .apply_patch(&hunks[1].patch, PatchTarget::Index, false)
            .unwrap();

        let staged = test.git(&["diff", "--cached"]);
        assert!(staged.contains("+line 25 changed"));
        assert!(!staged.contains("+line 2 changed"));
        let unstaged = test.git(&["diff"]);
        assert!(unstaged.contains("+line 2 changed"));
        assert!(!unstaged.contains("+line 25 changed"));

        let staged_change = test.repository.status().unwrap().status.staged[0].clone();
        let staged_hunks = test.repository.working_hunks(&staged_change, true).unwrap();
        test.repository
            .apply_patch(&staged_hunks[0].patch, PatchTarget::Index, true)
            .unwrap();
        assert!(test.git(&["diff", "--cached"]).is_empty());
    }

    #[test]
    fn stages_a_hunk_whatever_the_personal_diff_settings() {
        let file = |changed: &[usize]| -> String {
            (1..=30)
                .map(|line| match line {
                    24 | 26 => "\n".to_string(),
                    line if changed.contains(&line) => format!("line {line} changed\n"),
                    line => format!("line {line}\n"),
                })
                .collect()
        };
        let settings = [
            ("diff.noprefix", "true"),
            ("diff.mnemonicPrefix", "true"),
            ("color.diff", "always"),
            ("diff.suppressBlankEmpty", "true"),
            ("diff.shout.textconv", "sed -e s/line/LINE/"),
        ];
        for (setting, value) in settings {
            let test = TestRepository::new();
            test.write(".gitattributes", "*.txt diff=shout\n");
            test.write("main.txt", &file(&[]));
            test.commit_file("src/main.txt", &file(&[]), "First");
            test.write("src/main.txt", &file(&[2, 25]));
            test.git(&["config", setting, value]);
            let change = test.repository.status().unwrap().status.unstaged[0].clone();

            let hunks = test.repository.working_hunks(&change, false).unwrap();
            assert_eq!(hunks.len(), 2, "{setting}");
            test.repository
                .apply_patch(&hunks[1].patch, PatchTarget::Index, false)
                .unwrap_or_else(|error| panic!("{setting}: {error}"));

            assert_eq!(
                test.git(&["show", ":src/main.txt"]),
                file(&[25]),
                "{setting}"
            );
            assert_eq!(test.git(&["show", ":main.txt"]), file(&[]), "{setting}");
        }
    }

    #[test]
    fn stages_a_submodule_hunk_whatever_the_submodule_diff_setting() {
        let dependency = TestRepository::new();
        let first = dependency.commit_file("lib.txt", "one\n", "First");
        let second = dependency.commit_file("lib.txt", "two\n", "Second");
        for setting in ["diff", "log"] {
            let test = TestRepository::new();
            test.commit_file("a.txt", "a\n", "First");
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
            test.git(&["-C", "libs/dep", "checkout", "--quiet", "--detach", &first]);
            test.git(&["add", "libs/dep"]);
            test.git(&["commit", "--quiet", "-m", "Add the dependency"]);
            test.git(&["-C", "libs/dep", "checkout", "--quiet", "--detach", &second]);
            test.git(&["config", "diff.submodule", setting]);
            let change = test.repository.status().unwrap().status.unstaged[0].clone();

            let hunks = test.repository.working_hunks(&change, false).unwrap();
            assert_eq!(hunks.len(), 1, "{setting}");
            test.repository
                .apply_patch(&hunks[0].patch, PatchTarget::Index, false)
                .unwrap_or_else(|error| panic!("{setting}: {error}"));

            assert_eq!(test.git(&["rev-parse", ":libs/dep"]).trim(), second);
            assert_eq!(test.read("libs/dep/lib.txt"), "two\n", "{setting}");
            assert!(test.repository.status().unwrap().status.unstaged.is_empty());
        }
    }

    #[test]
    fn unstages_a_hunk_of_a_renamed_file_without_undoing_the_rename() {
        let mut renames = vec![("old name.txt", "new name.txt")];
        if cfg!(unix) {
            renames.push(("old.txt", "new \"quoted\"\tname.txt"));
        }
        for (old_path, new_path) in renames {
            let test = TestRepository::new();
            test.commit_file(old_path, &numbered_lines(&[]), "First");
            test.git(&["mv", old_path, new_path]);
            test.write(new_path, &numbered_lines(&[2, 25]));
            test.repository.stage(&[new_path.to_string()]).unwrap();
            let rename = test.repository.status().unwrap().status.staged[0].clone();
            assert_eq!(rename.kind, ChangeKind::Renamed);
            let hunks = test.repository.working_hunks(&rename, true).unwrap();
            assert_eq!(hunks.len(), 2);

            test.repository
                .apply_patch(&hunks[0].patch, PatchTarget::Index, true)
                .unwrap();

            let status = test.repository.status().unwrap().status;
            assert_eq!(status.staged, vec![rename], "{new_path}");
            assert_eq!(
                test.git(&["show", &format!(":{new_path}")]),
                numbered_lines(&[25])
            );
            assert_eq!(status.unstaged.len(), 1, "{new_path}");
            assert_eq!(status.unstaged[0].path, new_path);
        }
    }

    #[test]
    fn discards_a_single_hunk() {
        let (test, change) = repository_with_two_hunks();
        let hunks = test.repository.working_hunks(&change, false).unwrap();

        test.repository
            .apply_patch(&hunks[0].patch, PatchTarget::WorkingTree, true)
            .unwrap();

        assert_eq!(test.read("file.txt"), numbered_lines(&[25]));

        test.repository
            .apply_patch(&hunks[0].patch, PatchTarget::WorkingTree, false)
            .unwrap();
        assert_eq!(test.read("file.txt"), numbered_lines(&[2, 25]));
    }

    #[test]
    fn has_no_hunks_for_untracked_files() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        test.write("new.txt", "new\n");
        let change = test.repository.status().unwrap().status.unstaged[0].clone();

        assert!(
            test.repository
                .working_hunks(&change, false)
                .unwrap()
                .is_empty()
        );
    }
}
