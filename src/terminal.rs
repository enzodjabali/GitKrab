use std::path::Path;

pub fn open(folder: &Path) -> Result<(), String> {
    if !folder.is_dir() {
        return Err(format!("{} is not a folder", folder.display()));
    }
    platform::open(folder)
}

#[cfg(all(unix, not(target_os = "macos")))]
use freedesktop as platform;
#[cfg(target_os = "macos")]
use macos as platform;
#[cfg(target_os = "windows")]
use windows as platform;

#[cfg(all(unix, not(target_os = "macos")))]
mod freedesktop {
    use std::ffi::{OsStr, OsString};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};

    const NO_TERMINAL: &str =
        "No terminal was found. Install one or set the TERMINAL environment variable to it";

    const KNOWN_TERMINALS: [(&str, &[&str]); 15] = [
        ("xdg-terminal-exec", &[]),
        ("x-terminal-emulator", &[]),
        ("ptyxis", &["--new-window", "--working-directory"]),
        ("kgx", &["--working-directory"]),
        ("gnome-terminal", &["--working-directory"]),
        ("konsole", &["--workdir"]),
        ("xfce4-terminal", &["--working-directory"]),
        ("mate-terminal", &["--working-directory"]),
        ("tilix", &["--working-directory"]),
        ("terminator", &["--working-directory"]),
        ("kitty", &["--directory"]),
        ("alacritty", &["--working-directory"]),
        ("wezterm", &["start", "--cwd"]),
        ("foot", &["--working-directory"]),
        ("xterm", &[]),
    ];

    #[derive(Debug, PartialEq, Eq)]
    pub struct Launch {
        pub program: OsString,
        pub arguments: Vec<OsString>,
    }

    pub fn open(folder: &Path) -> Result<(), String> {
        let configured = std::env::var_os("TERMINAL");
        let search_path = std::env::var_os("PATH").unwrap_or_default();
        open_with(configured.as_deref(), &search_path, folder)
    }

    pub fn open_with(
        configured: Option<&OsStr>,
        search_path: &OsStr,
        folder: &Path,
    ) -> Result<(), String> {
        let mut failure = None;
        for launch in launches(configured, folder) {
            let Some(program) = locate(&launch.program, search_path) else {
                continue;
            };
            match spawn_detached(&program, &launch.arguments, folder) {
                Ok(()) => return Ok(()),
                Err(error) => {
                    failure.get_or_insert_with(|| {
                        format!("{} could not be started: {error}", program.display())
                    });
                }
            }
        }
        Err(failure.unwrap_or_else(|| NO_TERMINAL.to_string()))
    }

    pub fn launches(configured: Option<&OsStr>, folder: &Path) -> Vec<Launch> {
        let configured = configured.filter(|program| !program.is_empty());
        let known = KNOWN_TERMINALS
            .iter()
            .map(|(program, _)| OsStr::new(program))
            .filter(|program| Some(*program) != configured);
        configured
            .into_iter()
            .chain(known)
            .map(|program| launch(program, folder))
            .collect()
    }

    fn launch(program: &OsStr, folder: &Path) -> Launch {
        let name = Path::new(program).file_name();
        let folder_options = KNOWN_TERMINALS
            .iter()
            .find(|(known, _)| name == Some(OsStr::new(known)))
            .map(|(_, options)| *options)
            .unwrap_or_default();
        let mut arguments: Vec<OsString> = folder_options.iter().map(OsString::from).collect();
        if !folder_options.is_empty() {
            arguments.push(folder.as_os_str().to_owned());
        }
        Launch {
            program: program.to_owned(),
            arguments,
        }
    }

    pub fn locate(program: &OsStr, search_path: &OsStr) -> Option<PathBuf> {
        let program = Path::new(program);
        if program.components().count() > 1 {
            let program = std::path::absolute(program).ok()?;
            return is_program(&program).then_some(program);
        }
        std::env::split_paths(search_path)
            .filter(|folder| folder.is_absolute())
            .map(|folder| folder.join(program))
            .find(|candidate| is_program(candidate))
    }

    fn is_program(path: &Path) -> bool {
        path.metadata()
            .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
    }

    fn spawn_detached(
        program: &Path,
        arguments: &[OsString],
        folder: &Path,
    ) -> std::io::Result<()> {
        let mut command = Command::new(program);
        for name in crate::graphics::variables_set_for_this_app() {
            command.env_remove(name);
        }
        let mut child = command
            .args(arguments)
            .current_dir(folder)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()?;
        std::thread::Builder::new()
            .name("terminal-reaper".into())
            .spawn(move || child.wait())
            .ok();
        Ok(())
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::path::Path;
    use std::process::{Command, Stdio};

    pub fn open(folder: &Path) -> Result<(), String> {
        let status = Command::new("/usr/bin/open")
            .args(["-a", "Terminal"])
            .arg(folder)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|error| format!("Terminal could not be started: {error}"))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("Terminal could not open {}", folder.display()))
        }
    }
}

#[cfg(target_os = "windows")]
mod windows {
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;

    pub fn open(folder: &Path) -> Result<(), String> {
        let opened_in_windows_terminal = windows_terminal_programs().into_iter().any(|program| {
            Command::new(program)
                .arg("-d")
                .arg(folder)
                .current_dir(folder)
                .spawn()
                .is_ok()
        });
        if opened_in_windows_terminal {
            return Ok(());
        }
        Command::new("cmd.exe")
            .current_dir(folder)
            .creation_flags(CREATE_NEW_CONSOLE)
            .spawn()
            .map(drop)
            .map_err(|error| format!("No terminal could be started: {error}"))
    }

    fn windows_terminal_programs() -> Vec<PathBuf> {
        let installed = std::env::var_os("LOCALAPPDATA")
            .map(|local| Path::new(&local).join(r"Microsoft\WindowsApps\wt.exe"));
        [PathBuf::from("wt.exe")]
            .into_iter()
            .chain(installed)
            .collect()
    }
}

#[cfg(all(test, unix, not(target_os = "macos")))]
mod tests {
    use std::ffi::{OsStr, OsString};
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    use super::freedesktop::{Launch, launches, locate, open_with};

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("gitkrab-terminal-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn program(&self, name: &str, script: &str) -> PathBuf {
            let program = self.0.join(name);
            fs::write(&program, script).unwrap();
            fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
            program
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn programs(launches: &[Launch]) -> Vec<&str> {
        launches
            .iter()
            .map(|launch| launch.program.to_str().unwrap())
            .collect()
    }

    fn arguments_of<'a>(launches: &'a [Launch], program: &str) -> &'a [OsString] {
        &launches
            .iter()
            .find(|launch| launch.program == program)
            .unwrap()
            .arguments
    }

    fn os(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    #[test]
    fn without_a_configured_terminal_the_known_ones_are_tried_in_order() {
        let tried = launches(None, Path::new("/work/repo"));
        assert_eq!(
            programs(&tried),
            [
                "xdg-terminal-exec",
                "x-terminal-emulator",
                "ptyxis",
                "kgx",
                "gnome-terminal",
                "konsole",
                "xfce4-terminal",
                "mate-terminal",
                "tilix",
                "terminator",
                "kitty",
                "alacritty",
                "wezterm",
                "foot",
                "xterm",
            ]
        );
        assert_eq!(
            tried,
            launches(Some(OsStr::new("")), Path::new("/work/repo"))
        );
    }

    #[test]
    fn each_known_terminal_is_told_the_folder_with_its_own_option() {
        let launches = launches(None, Path::new("/work/repo"));
        assert!(arguments_of(&launches, "xdg-terminal-exec").is_empty());
        assert!(arguments_of(&launches, "x-terminal-emulator").is_empty());
        assert!(arguments_of(&launches, "xterm").is_empty());
        assert_eq!(
            arguments_of(&launches, "ptyxis"),
            os(&["--new-window", "--working-directory", "/work/repo"])
        );
        assert_eq!(
            arguments_of(&launches, "konsole"),
            os(&["--workdir", "/work/repo"])
        );
        assert_eq!(
            arguments_of(&launches, "kitty"),
            os(&["--directory", "/work/repo"])
        );
        assert_eq!(
            arguments_of(&launches, "wezterm"),
            os(&["start", "--cwd", "/work/repo"])
        );
        assert_eq!(
            arguments_of(&launches, "gnome-terminal"),
            os(&["--working-directory", "/work/repo"])
        );
    }

    #[test]
    fn a_configured_terminal_comes_first_and_keeps_the_option_of_a_known_one() {
        let folder = Path::new("/work/repo");
        let unknown = launches(Some(OsStr::new("my-terminal")), folder);
        assert_eq!(
            programs(&unknown)[..2],
            ["my-terminal", "xdg-terminal-exec"]
        );
        assert!(unknown[0].arguments.is_empty());
        assert_eq!(unknown.len(), 16);

        let known = launches(Some(OsStr::new("/opt/kitty/bin/kitty")), folder);
        assert_eq!(known[0].program, "/opt/kitty/bin/kitty");
        assert_eq!(known[0].arguments, os(&["--directory", "/work/repo"]));

        let listed = launches(Some(OsStr::new("foot")), folder);
        assert_eq!(programs(&listed)[0], "foot");
        assert_eq!(
            programs(&listed).iter().filter(|p| **p == "foot").count(),
            1
        );
    }

    #[test]
    fn a_folder_with_spaces_and_quotes_is_passed_as_one_argument() {
        let folder = Path::new("/work/my \"odd\" repo's; $(touch x)");
        let launches = launches(None, folder);
        assert_eq!(
            arguments_of(&launches, "alacritty"),
            [
                OsString::from("--working-directory"),
                folder.as_os_str().to_owned()
            ]
        );
    }

    #[test]
    fn programs_are_found_on_the_search_path_only_when_executable() {
        let scratch = Scratch::new("locate");
        let found = scratch.program("found-terminal", "#!/bin/sh\n");
        fs::write(scratch.0.join("plain-file"), "").unwrap();
        let search_path = std::env::join_paths(["relative", scratch.0.to_str().unwrap()]).unwrap();

        assert_eq!(
            locate(OsStr::new("found-terminal"), &search_path),
            Some(found.clone())
        );
        assert_eq!(locate(OsStr::new("plain-file"), &search_path), None);
        assert_eq!(locate(OsStr::new("missing"), &search_path), None);
        assert_eq!(locate(found.as_os_str(), OsStr::new("")), Some(found));
    }

    #[test]
    fn the_terminal_starts_in_the_folder_with_the_folder_as_a_single_argument() {
        let scratch = Scratch::new("open");
        let folder = scratch.0.join("my \"odd\" repo's");
        fs::create_dir(&folder).unwrap();
        let record = scratch.0.join("record");
        let script = format!(
            "#!/bin/sh\n{{ pwd; printf '%s\\n' \"$@\"; }} > '{}.part'\nmv '{0}.part' '{0}'\n",
            record.display()
        );
        let kitty = scratch.program("kitty", &script);

        open_with(Some(kitty.as_os_str()), OsStr::new(""), &folder).unwrap();

        let started = Instant::now();
        while !record.exists() && started.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(20));
        }
        let recorded = fs::read_to_string(&record).unwrap();
        let expected = format!("{0}\n--directory\n{0}\n", folder.display());
        assert_eq!(recorded, expected);
    }

    #[test]
    fn without_any_terminal_the_reason_is_explained() {
        let scratch = Scratch::new("none");
        let error = open_with(None, scratch.0.as_os_str(), &scratch.0).unwrap_err();
        assert!(error.contains("TERMINAL"));
    }
}
