use std::ffi::OsString;
use std::fmt;
use std::io::IsTerminal;
use std::path::{Component, Path, PathBuf};

use crate::git::{GitResult, Repository};

pub const PROGRAM: &str = "gitkrab";
const DETACHED_VARIABLE: &str = "GITKRAB_DETACHED";
const END_OF_OPTIONS: &str = "--";
const MACOS_PROCESS_SERIAL_PREFIX: &str = "-psn_";
const USAGE_EXIT_CODE: i32 = 2;
const NOT_A_REPOSITORY_EXIT_CODE: i32 = 1;
#[cfg(unix)]
const LAUNCH_LOG: &str = "gitkrab.log";
const DISPLAY_VARIABLES: [&str; 2] = ["DISPLAY", "WAYLAND_DISPLAY"];
const NEEDS_DISPLAY_VARIABLE: bool = cfg!(all(unix, not(target_os = "macos")));

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OpenRequest {
    pub repository: Option<PathBuf>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ArgumentError {
    UnknownOption(String),
    SeveralPaths,
}

impl fmt::Display for ArgumentError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ArgumentError::UnknownOption(option) => write!(
                formatter,
                "unknown option {option}, usage: {PROGRAM} [<repository path>]"
            ),
            ArgumentError::SeveralPaths => write!(
                formatter,
                "give at most one repository path, usage: {PROGRAM} [<repository path>]"
            ),
        }
    }
}

pub fn requested_path(
    arguments: impl IntoIterator<Item = OsString>,
) -> Result<Option<PathBuf>, ArgumentError> {
    let mut paths = Vec::new();
    let mut options_ended = false;
    for argument in arguments {
        let text = argument.to_string_lossy();
        if !options_ended && text == END_OF_OPTIONS {
            options_ended = true;
        } else if !options_ended && text.starts_with(MACOS_PROCESS_SERIAL_PREFIX) {
            continue;
        } else if !options_ended && text.starts_with('-') {
            return Err(ArgumentError::UnknownOption(text.into_owned()));
        } else {
            paths.push(PathBuf::from(argument));
        }
    }
    if paths.len() > 1 {
        return Err(ArgumentError::SeveralPaths);
    }
    Ok(paths.pop())
}

pub fn absolute(path: &Path, current_directory: &Path) -> PathBuf {
    current_directory
        .join(path)
        .components()
        .filter(|component| *component != Component::CurDir)
        .collect()
}

pub fn repository_containing(path: &Path, current_directory: &Path) -> GitResult<PathBuf> {
    Repository::open(&absolute(path, current_directory))
        .map(|repository| repository.location().to_path_buf())
}

pub fn request_from_command_line() -> Result<OpenRequest, i32> {
    let path = requested_path(std::env::args_os().skip(1)).map_err(|error| {
        eprintln!("{PROGRAM}: {error}");
        USAGE_EXIT_CODE
    })?;
    let Some(path) = path else {
        return Ok(OpenRequest::default());
    };
    let current_directory = std::env::current_dir().unwrap_or_default();
    match repository_containing(&path, &current_directory) {
        Ok(repository) => Ok(OpenRequest {
            repository: Some(repository),
        }),
        Err(error) if std::io::stderr().is_terminal() => {
            eprintln!("{PROGRAM}: {error}");
            Err(NOT_A_REPOSITORY_EXIT_CODE)
        }
        Err(_) => Ok(OpenRequest {
            repository: Some(absolute(&path, &current_directory)),
        }),
    }
}

pub fn take_detached_marker() -> bool {
    let detached = std::env::var_os(DETACHED_VARIABLE).is_some();
    if detached {
        unsafe { std::env::remove_var(DETACHED_VARIABLE) };
    }
    detached
}

pub fn should_detach(supported: bool, already_detached: bool, in_terminal: bool) -> bool {
    supported && !already_detached && in_terminal
}

pub fn started_from_terminal() -> bool {
    std::io::stdin().is_terminal() || std::io::stdout().is_terminal()
}

pub fn display_available() -> bool {
    display_reachable(NEEDS_DISPLAY_VARIABLE, |name| std::env::var_os(name))
}

pub fn display_reachable(
    needs_variable: bool,
    variable: impl Fn(&str) -> Option<OsString>,
) -> bool {
    !needs_variable
        || DISPLAY_VARIABLES
            .iter()
            .any(|name| variable(name).is_some_and(|value| !value.is_empty()))
}

#[cfg(unix)]
pub fn detaching_arguments(request: &OpenRequest) -> Vec<OsString> {
    match &request.repository {
        Some(repository) => vec![END_OF_OPTIONS.into(), repository.clone().into_os_string()],
        None => Vec::new(),
    }
}

#[cfg(unix)]
pub const DETACHING_SUPPORTED: bool = true;

#[cfg(not(unix))]
pub const DETACHING_SUPPORTED: bool = false;

#[cfg(unix)]
pub fn detach(request: &OpenRequest, config_directory: &Path) -> std::io::Result<()> {
    use std::fs::File;
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};

    std::fs::create_dir_all(config_directory)?;
    let log = File::create(config_directory.join(LAUNCH_LOG))?;
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));
    let mut command = Command::new(std::env::current_exe()?);
    command
        .args(detaching_arguments(request))
        .env(DETACHED_VARIABLE, "1")
        .current_dir(home)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log);
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    command.spawn().map(drop)
}

#[cfg(not(unix))]
pub fn detach(_request: &OpenRequest, _config_directory: &Path) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::test_support::TestRepository;

    fn parsed(arguments: &[&str]) -> Result<Option<PathBuf>, ArgumentError> {
        requested_path(arguments.iter().map(OsString::from))
    }

    #[test]
    fn opens_nothing_without_arguments() {
        assert_eq!(parsed(&[]), Ok(None));
    }

    #[test]
    fn takes_a_single_path() {
        assert_eq!(parsed(&["."]), Ok(Some(PathBuf::from("."))));
        assert_eq!(
            parsed(&["/home/dev/repos/demo"]),
            Ok(Some(PathBuf::from("/home/dev/repos/demo")))
        );
    }

    #[test]
    fn takes_a_path_that_looks_like_an_option_after_the_end_of_options() {
        assert_eq!(parsed(&["--", "-odd"]), Ok(Some(PathBuf::from("-odd"))));
    }

    #[test]
    fn refuses_unknown_options_and_several_paths() {
        assert_eq!(
            parsed(&["--wait"]),
            Err(ArgumentError::UnknownOption("--wait".to_string()))
        );
        assert_eq!(parsed(&["one", "two"]), Err(ArgumentError::SeveralPaths));
    }

    #[test]
    fn ignores_the_process_serial_number_older_macos_versions_pass() {
        assert_eq!(parsed(&["-psn_0_12345"]), Ok(None));
    }

    #[test]
    fn resolves_relative_paths_against_the_current_directory() {
        let current = Path::new("/home/dev/work");

        assert_eq!(absolute(Path::new("."), current), current);
        assert_eq!(
            absolute(Path::new("./repo/."), current),
            Path::new("/home/dev/work/repo")
        );
        assert_eq!(
            absolute(Path::new("../other"), current),
            Path::new("/home/dev/work/../other")
        );
        assert_eq!(
            absolute(Path::new("/srv/repo"), current),
            Path::new("/srv/repo")
        );
    }

    #[test]
    fn resolves_a_folder_inside_a_repository_to_the_repository() {
        let test = TestRepository::new();
        let location = test.repository.location();
        let inside = location.join("nested").join("deeper");
        std::fs::create_dir_all(&inside).unwrap();

        let from_inside = repository_containing(Path::new("."), &inside);
        let from_above = repository_containing(
            Path::new(location.file_name().unwrap()),
            location.parent().unwrap(),
        );

        assert_eq!(from_inside.unwrap(), location);
        assert_eq!(from_above.unwrap(), location);
    }

    #[test]
    fn reports_a_folder_that_is_not_a_repository() {
        let test = TestRepository::new();
        let outside = test.repository.location().with_extension("elsewhere");
        std::fs::create_dir_all(&outside).unwrap();

        let missing = repository_containing(Path::new("missing"), &outside);
        let plain = repository_containing(Path::new("."), &outside);

        std::fs::remove_dir_all(&outside).unwrap();
        assert!(missing.is_err());
        assert!(plain.is_err());
    }

    #[test]
    fn detaches_only_a_first_launch_from_a_terminal_where_supported() {
        assert!(should_detach(true, false, true));
        assert!(!should_detach(true, true, true));
        assert!(!should_detach(true, false, false));
        assert!(!should_detach(false, false, true));
    }

    #[test]
    fn needs_a_display_variable_only_where_the_system_uses_one() {
        let set = |value: &'static str| move |name: &str| (name == value).then(|| "1".into());
        let empty = |_: &str| Some(OsString::new());
        let unset = |_: &str| None;

        assert!(display_reachable(true, set("DISPLAY")));
        assert!(display_reachable(true, set("WAYLAND_DISPLAY")));
        assert!(!display_reachable(true, empty));
        assert!(!display_reachable(true, unset));
        assert!(display_reachable(false, unset));
    }

    #[cfg(unix)]
    #[test]
    fn hands_the_resolved_path_to_the_detached_process() {
        let request = OpenRequest {
            repository: Some(PathBuf::from("/home/dev/repos/demo")),
        };

        assert_eq!(
            detaching_arguments(&request),
            vec![OsString::from("--"), OsString::from("/home/dev/repos/demo")]
        );
        assert!(detaching_arguments(&OpenRequest::default()).is_empty());
    }
}
