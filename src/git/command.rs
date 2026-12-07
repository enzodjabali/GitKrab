use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use super::askpass;
use super::config_repair;
use super::error::{GitError, GitResult};

pub(super) const GIT_PROGRAM: &str = "git";
const BASE_ARGUMENTS: [&str; 6] = [
    "-c",
    "core.quotepath=false",
    "-c",
    "color.ui=never",
    "-c",
    "log.showSignature=false",
];
const LITERAL_PATHSPEC: &str = ":(literal)";
const EXCLUDED_PATHSPEC: &str = ":(exclude,literal)";
const PATHSPECS_FROM_INPUT: [&str; 2] = ["--pathspec-from-file=-", "--pathspec-file-nul"];

pub fn literal_pathspec(path: &str) -> String {
    format!("{LITERAL_PATHSPEC}{path}")
}

pub fn excluded_pathspec(path: &str) -> String {
    format!("{EXCLUDED_PATHSPEC}{path}")
}

pub struct GitCommand {
    directory: Option<PathBuf>,
    arguments: Vec<OsString>,
    environment: Vec<(String, String)>,
    input: Option<Vec<u8>>,
    accepted_exit_codes: Vec<i32>,
    prompts_allowed: bool,
}

impl GitCommand {
    pub fn new() -> Self {
        Self {
            directory: None,
            arguments: Vec::new(),
            environment: Vec::new(),
            input: None,
            accepted_exit_codes: vec![0],
            prompts_allowed: true,
        }
    }

    pub fn directory(mut self, directory: &Path) -> Self {
        self.directory = Some(directory.to_path_buf());
        self
    }

    pub fn arg(mut self, argument: impl AsRef<OsStr>) -> Self {
        self.arguments.push(argument.as_ref().to_os_string());
        self
    }

    pub fn args<I, S>(mut self, arguments: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        for argument in arguments {
            self.arguments.push(argument.as_ref().to_os_string());
        }
        self
    }

    pub fn literal_paths<I, S>(mut self, paths: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.arguments.push(OsString::from("--"));
        for path in paths {
            let mut pathspec = OsString::from(LITERAL_PATHSPEC);
            pathspec.push(path.as_ref());
            self.arguments.push(pathspec);
        }
        self
    }

    pub fn pathspecs_from_input(self, pathspecs: &[String]) -> Self {
        let input: Vec<u8> = pathspecs
            .iter()
            .flat_map(|pathspec| pathspec.bytes().chain([0]))
            .collect();
        self.args(PATHSPECS_FROM_INPUT).input(input)
    }

    pub fn env(mut self, key: &str, value: &str) -> Self {
        self.environment.push((key.to_string(), value.to_string()));
        self
    }

    pub fn input(mut self, input: impl Into<Vec<u8>>) -> Self {
        self.input = Some(input.into());
        self
    }

    pub fn accept_exit_code(mut self, code: i32) -> Self {
        self.accepted_exit_codes.push(code);
        self
    }

    pub fn without_prompts(mut self) -> Self {
        self.prompts_allowed = false;
        self
    }

    pub fn run(self) -> GitResult<()> {
        self.output().map(|_| ())
    }

    pub fn text(self) -> GitResult<String> {
        self.output().map(|bytes| {
            String::from_utf8(bytes)
                .unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned())
        })
    }

    pub fn output(self) -> GitResult<Vec<u8>> {
        self.attempt(None)
            .or_else(|error| self.retry_after_repair(error, None))
    }

    pub fn write_output(self, file: File) -> GitResult<()> {
        self.attempt(Some(file.try_clone()?))
            .or_else(|error| self.retry_after_repair(error, Some(file)))
            .map(|_| ())
    }

    fn retry_after_repair(&self, error: GitError, stdout: Option<File>) -> GitResult<Vec<u8>> {
        if config_repair::remove_empty_values(&error, self.directory.as_deref(), &self.environment)
        {
            self.attempt(stdout)
        } else {
            Err(error)
        }
    }

    fn attempt(&self, stdout: Option<File>) -> GitResult<Vec<u8>> {
        let mut command = self.build();
        if let Some(file) = stdout {
            command.stdout(Stdio::from(file));
        }
        let mut child = command.spawn().map_err(|error| self.spawn_error(error))?;

        let writer = self.input.clone().and_then(|input| {
            child.stdin.take().map(|mut stdin| {
                std::thread::spawn(move || {
                    let _ = stdin.write_all(&input);
                })
            })
        });

        let output = child.wait_with_output()?;
        if let Some(writer) = writer {
            let _ = writer.join();
        }

        finish(&self.accepted_exit_codes, self.describe(), output)
    }

    fn spawn_error(&self, error: std::io::Error) -> GitError {
        match &self.directory {
            Some(directory) if !directory.is_dir() => GitError::Io(format!(
                "The folder {} cannot be found",
                directory.display()
            )),
            _ if error.kind() == ErrorKind::NotFound => GitError::GitNotFound,
            _ => GitError::Io(error.to_string()),
        }
    }

    fn build(&self) -> Command {
        let mut command = Command::new(GIT_PROGRAM);
        command.args(BASE_ARGUMENTS).args(&self.arguments);
        if let Some(directory) = &self.directory {
            command.current_dir(directory);
        }
        command
            .env("LC_ALL", "C")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_EDITOR", "true")
            .env("GIT_SEQUENCE_EDITOR", "true")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .envs(self.environment.iter().map(|(key, value)| (key, value)))
            .stdin(if self.input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if self.prompts_allowed {
            askpass::allow_prompts(&mut command);
        } else {
            askpass::forbid_prompts(&mut command);
        }
        hide_console_window(&mut command);
        command
    }

    fn describe(&self) -> String {
        let arguments: Vec<String> = self
            .arguments
            .iter()
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect();
        format!("{GIT_PROGRAM} {}", arguments.join(" "))
    }
}

impl Default for GitCommand {
    fn default() -> Self {
        Self::new()
    }
}

fn finish(accepted_exit_codes: &[i32], description: String, output: Output) -> GitResult<Vec<u8>> {
    let code = output.status.code().unwrap_or(-1);
    if accepted_exit_codes.contains(&code) {
        return Ok(output.stdout);
    }

    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    Err(GitError::CommandFailed {
        command: description,
        message: if stderr.is_empty() { stdout } else { stderr },
    })
}

#[cfg(windows)]
pub(super) fn hide_console_window(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
pub(super) fn hide_console_window(_command: &mut Command) {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::test_support::TestRepository;

    #[test]
    fn reports_a_missing_folder_instead_of_a_missing_git() {
        let test = TestRepository::new();
        let missing = test.repository.root().join("renamed");

        let error = GitCommand::new()
            .directory(&missing)
            .args(["status"])
            .run()
            .unwrap_err();

        assert_ne!(error, GitError::GitNotFound);
        assert!(
            error.to_string().contains(&missing.display().to_string()),
            "{error}"
        );
    }

    #[test]
    fn reads_the_output_as_text_even_when_it_is_not_valid_utf8() {
        let test = TestRepository::new();
        test.write_bytes("latin.txt", b"caf\xe9\n");
        test.write("plain.txt", "caf\u{e9}\n");
        let text = |arguments: &[&str]| test.repository.git().args(arguments).text().unwrap();
        let content = |path: &str| {
            let id = text(&["hash-object", "-w", path]);
            text(&["cat-file", "blob", id.trim()])
        };

        assert_eq!(content("latin.txt"), "caf\u{fffd}\n");
        assert_eq!(content("plain.txt"), "caf\u{e9}\n");
    }

    #[test]
    fn removes_empty_config_values_that_stop_git_and_runs_the_command_again() {
        let test = TestRepository::new();
        let global = test.repository.root().join(".git").join("global-config");
        std::fs::write(
            &global,
            "[user]\n\tname = Kept\n[gpg]\n\tformat =\n\tformat\n[core]\n\tabbrev = 9\n",
        )
        .unwrap();
        let global_path = global.display().to_string();

        let read = test
            .repository
            .git()
            .env("GIT_CONFIG_GLOBAL", &global_path)
            .args(["config", "--get", "user.name"])
            .text()
            .unwrap();
        assert_eq!(read.trim(), "Kept");

        let signed = test
            .repository
            .git()
            .env("GIT_CONFIG_GLOBAL", &global_path)
            .args(["commit", "--allow-empty", "-S", "-m", "signed"])
            .run();
        if let Err(error) = signed {
            assert!(!error.to_string().contains("gpg.format"), "{error}");
        }

        let repaired = std::fs::read_to_string(&global).unwrap();
        assert!(!repaired.contains("format"), "{repaired}");
        assert!(repaired.contains("name = Kept"), "{repaired}");
        assert!(repaired.contains("abbrev = 9"), "{repaired}");
    }

    #[test]
    fn leaves_the_config_alone_when_a_value_is_wrong_but_not_empty() {
        let test = TestRepository::new();
        let global = test.repository.root().join(".git").join("global-config");
        let content = "[gpg]\n\tformat = pgp\n";
        std::fs::write(&global, content).unwrap();

        let error = test
            .repository
            .git()
            .env("GIT_CONFIG_GLOBAL", &global.display().to_string())
            .args(["commit", "--allow-empty", "-S", "-m", "signed"])
            .run()
            .unwrap_err();

        assert!(error.to_string().contains("gpg.format"), "{error}");
        assert_eq!(std::fs::read_to_string(&global).unwrap(), content);
    }
}
