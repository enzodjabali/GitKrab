use std::fmt;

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
