use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

const SOFTWARE_DRIVER_LIBRARY: &str = "libvulkan_lvp";
const DRIVER_FOLDER: &str = "vulkan/icd.d";
const DRIVER_EXTENSION: &str = "json";
const NO_DRIVER: &str = "/dev/null/vulkan-driver.json";
const DRIVER_LIST_VARIABLES: [&str; 2] = ["VK_DRIVER_FILES", "VK_ICD_FILENAMES"];
const DRIVER_CHOICE_VARIABLES: [&str; 5] = [
    "VK_DRIVER_FILES",
    "VK_ICD_FILENAMES",
    "VK_ADD_DRIVER_FILES",
    "VK_LOADER_DRIVERS_SELECT",
    "VK_LOADER_DRIVERS_DISABLE",
];
const WAYLAND_DISPLAY: &str = "WAYLAND_DISPLAY";
const X11_DISPLAY: &str = "DISPLAY";
const HOME: &str = "HOME";
const CONFIG_HOME: &str = "XDG_CONFIG_HOME";
const CONFIG_DIRS: &str = "XDG_CONFIG_DIRS";
const DATA_HOME: &str = "XDG_DATA_HOME";
const DATA_DIRS: &str = "XDG_DATA_DIRS";
const DEFAULT_CONFIG_HOME: &str = ".config";
const DEFAULT_DATA_HOME: &str = ".local/share";
const DEFAULT_CONFIG_DIRS: &str = "/etc/xdg";
const DEFAULT_DATA_DIRS: &str = "/usr/local/share:/usr/share";
const SYSTEM_CONFIG_DIR: &str = "/etc";

static DRIVER_LIST_REPLACED: AtomicBool = AtomicBool::new(false);

pub fn avoid_software_vulkan_on_x11() {
    if !cfg!(any(target_os = "linux", target_os = "freebsd")) {
        return;
    }
    let variable = |name: &str| std::env::var_os(name);
    let Some(drivers) = drivers_without_software(&variable, Path::new(SYSTEM_CONFIG_DIR)) else {
        return;
    };
    for name in DRIVER_LIST_VARIABLES {
        unsafe { std::env::set_var(name, &drivers) };
    }
    DRIVER_LIST_REPLACED.store(true, Ordering::Relaxed);
}

pub fn variables_set_for_this_app() -> &'static [&'static str] {
    if DRIVER_LIST_REPLACED.load(Ordering::Relaxed) {
        &DRIVER_LIST_VARIABLES
    } else {
        &[]
    }
}

fn drivers_without_software(
    variable: &impl Fn(&str) -> Option<OsString>,
    system_config: &Path,
) -> Option<OsString> {
    let is_set = |name: &str| variable(name).is_some_and(|value| !value.is_empty());
    if is_set(WAYLAND_DISPLAY) || !is_set(X11_DISPLAY) {
        return None;
    }
    if DRIVER_CHOICE_VARIABLES.iter().any(|name| is_set(name)) {
        return None;
    }
    let (software, hardware): (Vec<PathBuf>, Vec<PathBuf>) =
        driver_folders(variable, system_config)
            .iter()
            .flat_map(|folder| manifests_in(folder))
            .partition(|manifest| is_software(manifest));
    if software.is_empty() {
        return None;
    }
    if hardware.is_empty() {
        return Some(OsString::from(NO_DRIVER));
    }
    std::env::join_paths(hardware).ok()
}

fn driver_folders(
    variable: &impl Fn(&str) -> Option<OsString>,
    system_config: &Path,
) -> Vec<PathBuf> {
    let value = |name: &str| variable(name).filter(|value| !value.is_empty());
    let home = value(HOME).map(PathBuf::from);
    let personal = |name: &str, fallback: &str| {
        value(name)
            .map(PathBuf::from)
            .or_else(|| home.as_ref().map(|home| home.join(fallback)))
    };
    let shared = |name: &str, fallback: &str| -> Vec<PathBuf> {
        let list = value(name).unwrap_or_else(|| OsString::from(fallback));
        std::env::split_paths(&list).collect()
    };
    let mut folders = Vec::new();
    folders.extend(personal(CONFIG_HOME, DEFAULT_CONFIG_HOME));
    folders.extend(shared(CONFIG_DIRS, DEFAULT_CONFIG_DIRS));
    folders.push(system_config.to_path_buf());
    folders.extend(personal(DATA_HOME, DEFAULT_DATA_HOME));
    folders.extend(shared(DATA_DIRS, DEFAULT_DATA_DIRS));
    let mut seen = HashSet::new();
    folders
        .into_iter()
        .filter(|folder| folder.is_absolute())
        .map(|folder| folder.join(DRIVER_FOLDER))
        .filter(|folder| seen.insert(folder.clone()))
        .collect()
}

fn manifests_in(folder: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut manifests: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension() == Some(OsStr::new(DRIVER_EXTENSION)) && path.is_file())
        .collect();
    manifests.sort();
    manifests
}

fn is_software(manifest: &Path) -> bool {
    std::fs::read_to_string(manifest).is_ok_and(|text| text.contains(SOFTWARE_DRIVER_LIBRARY))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    struct Machine {
        root: PathBuf,
    }

    impl Machine {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("gitkrab-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            Self { root }
        }

        fn folder(&self, name: &str) -> PathBuf {
            self.root.join(name)
        }

        fn add_driver(&self, folder: &str, file: &str, library: &str) -> PathBuf {
            let path = self.folder(folder).join(DRIVER_FOLDER).join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(
                &path,
                format!(
                    "{{\"file_format_version\": \"1.0.0\", \"ICD\": {{\"library_path\": \"{library}\", \"api_version\": \"1.3.230\"}}}}"
                ),
            )
            .unwrap();
            path
        }

        fn environment(&self, extra: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> + use<> {
            let mut values: HashMap<String, OsString> = HashMap::from([
                (HOME.to_string(), self.folder("home").into_os_string()),
                (CONFIG_DIRS.to_string(), self.folder("xdg").into_os_string()),
                (DATA_DIRS.to_string(), self.folder("share").into_os_string()),
                (X11_DISPLAY.to_string(), OsString::from(":0")),
            ]);
            for (name, value) in extra {
                values.insert(name.to_string(), OsString::from(value));
            }
            move |name| values.get(name).cloned()
        }

        fn drivers(&self, extra: &[(&str, &str)]) -> Option<OsString> {
            drivers_without_software(&self.environment(extra), &self.folder("etc"))
        }
    }

    impl Drop for Machine {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn keeps_the_software_driver_away_from_an_x11_session() {
        let machine = Machine::new("vulkan-mixed");
        let intel = machine.add_driver("share", "intel_icd.x86_64.json", "libvulkan_intel.so");
        machine.add_driver("share", "lvp_icd.x86_64.json", "libvulkan_lvp.so");
        let nvidia = machine.add_driver("etc", "nvidia_icd.json", "libGLX_nvidia.so.0");
        let radeon = machine.add_driver("xdg", "radeon_icd.x86_64.json", "libvulkan_radeon.so");

        assert_eq!(
            machine.drivers(&[]),
            std::env::join_paths([radeon, nvidia, intel]).ok()
        );
    }

    #[test]
    fn leaves_no_vulkan_driver_when_only_the_software_one_exists() {
        let machine = Machine::new("vulkan-software");
        machine.add_driver("share", "lvp_icd.x86_64.json", "libvulkan_lvp.so");

        assert_eq!(machine.drivers(&[]), Some(OsString::from(NO_DRIVER)));
    }

    #[test]
    fn changes_nothing_without_the_software_driver() {
        let machine = Machine::new("vulkan-hardware");
        machine.add_driver("share", "intel_icd.x86_64.json", "libvulkan_intel.so");

        assert_eq!(machine.drivers(&[]), None);
    }

    #[test]
    fn changes_nothing_outside_x11_or_when_the_drivers_are_chosen_by_hand() {
        let machine = Machine::new("vulkan-untouched");
        machine.add_driver("share", "lvp_icd.x86_64.json", "libvulkan_lvp.so");

        assert_eq!(machine.drivers(&[(WAYLAND_DISPLAY, "wayland-0")]), None);
        assert_eq!(machine.drivers(&[(X11_DISPLAY, "")]), None);
        for name in DRIVER_CHOICE_VARIABLES {
            assert_eq!(
                machine.drivers(&[(name, "/opt/driver.json")]),
                None,
                "{name}"
            );
        }
        assert_eq!(
            machine.drivers(&[(WAYLAND_DISPLAY, "")]),
            Some(OsString::from(NO_DRIVER))
        );
    }

    #[test]
    fn looks_for_drivers_where_the_vulkan_loader_does() {
        let variable = |name: &str| match name {
            HOME => Some(OsString::from("/home/ada")),
            DATA_DIRS => Some(OsString::from("relative::/opt/share")),
            _ => None,
        };

        let folders = driver_folders(&variable, Path::new("/etc"));

        assert_eq!(
            folders,
            [
                "/home/ada/.config/vulkan/icd.d",
                "/etc/xdg/vulkan/icd.d",
                "/etc/vulkan/icd.d",
                "/home/ada/.local/share/vulkan/icd.d",
                "/opt/share/vulkan/icd.d",
            ]
            .map(PathBuf::from)
        );
    }

    #[test]
    fn looks_in_the_default_shared_folders_once() {
        let variable = |name: &str| match name {
            HOME => Some(OsString::from("/root")),
            CONFIG_HOME => Some(OsString::from("/etc")),
            _ => None,
        };

        let folders = driver_folders(&variable, Path::new("/etc"));

        assert_eq!(
            folders,
            [
                "/etc/vulkan/icd.d",
                "/etc/xdg/vulkan/icd.d",
                "/root/.local/share/vulkan/icd.d",
                "/usr/local/share/vulkan/icd.d",
                "/usr/share/vulkan/icd.d",
            ]
            .map(PathBuf::from)
        );
    }
}
