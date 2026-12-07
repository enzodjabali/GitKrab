use std::path::Path;
use std::process::{Command, Stdio};

use super::command::{GIT_PROGRAM, hide_console_window};
use super::error::GitError;

const BROKEN_KEY_MARKERS: [(&str, &str); 5] = [
    ("bad config variable '", "'"),
    ("missing value for '", "'"),
    ("invalid value for '", "': ''"),
    ("bad boolean config value '' for '", "'"),
    ("bad numeric config value '' for '", "'"),
];
const EMPTY_VALUE: &str = "!.";
const FILE_ORIGIN: &str = "file:";

pub fn remove_empty_values(
    error: &GitError,
    directory: Option<&Path>,
    environment: &[(String, String)],
) -> bool {
    let GitError::CommandFailed { message, .. } = error else {
        return false;
    };
    let config = |arguments: &[&str]| run_config(directory, environment, arguments);
    let mut repaired = false;
    for key in broken_keys(message) {
        let Some(entries) = config(&["--show-origin", "--null", "--get-all", &key]) else {
            continue;
        };
        for file in files_with_empty_value(&entries) {
            repaired |= config(&["--file", &file, "--unset-all", &key, EMPTY_VALUE]).is_some();
        }
    }
    repaired
}

fn broken_keys(message: &str) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    for line in message.lines() {
        for (prefix, suffix) in BROKEN_KEY_MARKERS {
            let Some(start) = line.find(prefix) else {
                continue;
            };
            let rest = &line[start + prefix.len()..];
            let Some(end) = rest.find(suffix) else {
                continue;
            };
            let key = &rest[..end];
            if is_config_key(key) && !keys.iter().any(|known| known == key) {
                keys.push(key.to_string());
            }
        }
    }
    keys
}

fn is_config_key(key: &str) -> bool {
    key.contains('.')
        && !key.starts_with('.')
        && !key.ends_with('.')
        && !key
            .chars()
            .any(|character| character.is_whitespace() || character == '\'')
}

fn files_with_empty_value(entries: &[u8]) -> Vec<String> {
    let fields: Vec<&[u8]> = entries.split(|byte| *byte == 0).collect();
    let mut files: Vec<String> = Vec::new();
    for [origin, value] in fields.as_chunks::<2>().0 {
        if !value.is_empty() {
            continue;
        }
        let origin = String::from_utf8_lossy(origin);
        if let Some(file) = origin.strip_prefix(FILE_ORIGIN)
            && !file.is_empty()
            && !files.iter().any(|known| known == file)
        {
            files.push(file.to_string());
        }
    }
    files
}

fn run_config(
    directory: Option<&Path>,
    environment: &[(String, String)],
    arguments: &[&str],
) -> Option<Vec<u8>> {
    let mut command = Command::new(GIT_PROGRAM);
    command.arg("config").args(arguments);
    if let Some(directory) = directory {
        command.current_dir(directory);
    }
    command
        .env("LC_ALL", "C")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .envs(environment.iter().map(|(key, value)| (key, value)))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    hide_console_window(&mut command);
    let output = command.output().ok()?;
    output.status.success().then_some(output.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_keys_git_refuses_to_read() {
        let message = "error: invalid value for 'gpg.format': ''\n\
             fatal: bad config variable 'gpg.format' in file '/Users/someone/.gitconfig' at line 10";
        assert_eq!(broken_keys(message), ["gpg.format"]);

        let message = "error: missing value for 'commit.template'\n\
             fatal: bad config variable 'commit.template' in file '.git/config' at line 7";
        assert_eq!(broken_keys(message), ["commit.template"]);

        assert_eq!(
            broken_keys("fatal: bad numeric config value '' for 'core.abbrev': invalid unit"),
            ["core.abbrev"]
        );
        assert_eq!(
            broken_keys("fatal: bad boolean config value '' for 'commit.gpgsign'"),
            ["commit.gpgsign"]
        );
    }

    #[test]
    fn ignores_errors_that_are_not_about_an_empty_value() {
        assert!(
            broken_keys("fatal: bad boolean config value 'maybe' for 'commit.gpgsign'").is_empty()
        );
        assert!(broken_keys("error: invalid value for 'gpg.format': 'pgp'").is_empty());
        assert!(
            broken_keys("fatal: not a git repository (or any of the parent directories): .git")
                .is_empty()
        );
        assert!(broken_keys("fatal: bad config variable 'nodot' in file 'x' at line 1").is_empty());
    }

    #[test]
    fn lists_each_file_holding_an_empty_value_once() {
        let entries = b"file:/home/a/.gitconfig\0\0file:.git/config\0ssh\0file:/home/a/.gitconfig\0\0command line:\0\0";
        assert_eq!(files_with_empty_value(entries), ["/home/a/.gitconfig"]);
        assert!(files_with_empty_value(b"file:.git/config\0openpgp\0").is_empty());
        assert!(files_with_empty_value(b"").is_empty());
    }
}
