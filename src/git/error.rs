use std::fmt;

const DISMISSED_PROMPT: &str = "unable to read askpass response";
const REJECTED_CREDENTIALS: &str = "Authentication failed";

#[derive(Debug, Clone, PartialEq)]
pub enum GitError {
    GitNotFound,
    NotARepository(String),
    CommandFailed { command: String, message: String },
    Io(String),
}

pub type GitResult<T> = Result<T, GitError>;

impl fmt::Display for GitError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GitError::GitNotFound => {
                write!(formatter, "git was not found, install it and try again")
            }
            GitError::NotARepository(path) => {
                write!(formatter, "{path} is not a git repository")
            }
            GitError::CommandFailed { command, message } => {
                if message.is_empty() {
                    write!(formatter, "{command} failed")
                } else if message.contains(DISMISSED_PROMPT) {
                    write!(formatter, "The authentication was cancelled")
                } else if message.contains(REJECTED_CREDENTIALS) {
                    write!(
                        formatter,
                        "The remote rejected the username or the password"
                    )
                } else {
                    write!(formatter, "{message}")
                }
            }
            GitError::Io(message) => write!(formatter, "{message}"),
        }
    }
}

impl std::error::Error for GitError {}

impl From<std::io::Error> for GitError {
    fn from(error: std::io::Error) -> Self {
        GitError::Io(error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failure(message: &str) -> String {
        GitError::CommandFailed {
            command: "git fetch".to_string(),
            message: message.to_string(),
        }
        .to_string()
    }

    #[test]
    fn explains_authentication_failures() {
        assert_eq!(
            failure("error: unable to read askpass response from '/usr/bin/gitkrab'"),
            "The authentication was cancelled"
        );
        assert_eq!(
            failure("fatal: Authentication failed for 'https://host/repo.git/'"),
            "The remote rejected the username or the password"
        );
    }

    #[test]
    fn keeps_other_messages_and_names_silent_commands() {
        assert_eq!(failure("fatal: bad revision"), "fatal: bad revision");
        assert_eq!(failure(""), "git fetch failed");
    }
}
