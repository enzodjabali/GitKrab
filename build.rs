use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const ICON: &str = "assets/brand/gitkrab.ico";
const PRODUCT_NAME: &str = "GitKrab";
const PUBLISHER: &str = "edj-labs";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={ICON}");
    println!("cargo:rerun-if-env-changed=VERSION");
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_os != "windows" {
        return;
    }
    if target_env != "msvc" {
        println!("cargo:warning=gitkrab.exe gets its icon only when built with the MSVC toolchain");
        return;
    }
    match resource_compiler() {
        Some(compiler) => embed_windows_resources(&compiler),
        None => println!(
            "cargo:warning=rc.exe from the Windows SDK was not found, gitkrab.exe is built without its icon"
        ),
    }
}

fn embed_windows_resources(compiler: &Path) {
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("set by cargo"));
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("set by cargo"));
    let script = out.join("gitkrab.rc");
    let compiled = out.join("gitkrab.res");
    let icon = manifest.join(ICON.split('/').collect::<PathBuf>());
    fs::write(&script, resource_script(&icon, &version()))
        .expect("the resource script is written to OUT_DIR");
    let status = Command::new(compiler)
        .arg("/nologo")
        .arg("/fo")
        .arg(&compiled)
        .arg(&script)
        .status()
        .unwrap_or_else(|error| panic!("{} could not start: {error}", compiler.display()));
    assert!(
        status.success(),
        "{} could not compile {}",
        compiler.display(),
        script.display()
    );
    println!("cargo:rustc-link-arg-bins={}", compiled.display());
}

fn version() -> String {
    env::var("VERSION")
        .ok()
        .filter(|version| !version.trim().is_empty())
        .unwrap_or_else(|| env::var("CARGO_PKG_VERSION").expect("set by cargo"))
}

fn version_numbers(version: &str) -> [u16; 4] {
    let release = version.trim().trim_start_matches('v');
    let dotted = release
        .split(|character: char| !character.is_ascii_digit() && character != '.')
        .next()
        .unwrap_or_default();
    let mut numbers = [0; 4];
    for (number, part) in numbers.iter_mut().zip(dotted.split('.')) {
        *number = part.parse().unwrap_or(0);
    }
    numbers
}

fn resource_script(icon: &Path, version: &str) -> String {
    let [major, minor, patch, build] = version_numbers(version);
    let numbers = format!("{major},{minor},{patch},{build}");
    let icon = icon.display().to_string().replace('\\', "\\\\");
    let version: String = version
        .trim()
        .chars()
        .filter(|character| *character != '"' && !character.is_control())
        .collect();
    format!(
        r#"1 ICON "{icon}"
1 VERSIONINFO
FILEVERSION {numbers}
PRODUCTVERSION {numbers}
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "CompanyName", "{PUBLISHER}"
      VALUE "FileDescription", "{PRODUCT_NAME}"
      VALUE "FileVersion", "{version}"
      VALUE "InternalName", "gitkrab"
      VALUE "LegalCopyright", "Copyright (C) 2026 {PUBLISHER}"
      VALUE "OriginalFilename", "gitkrab.exe"
      VALUE "ProductName", "{PRODUCT_NAME}"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#
    )
}

fn resource_compiler() -> Option<PathBuf> {
    on_path("rc.exe").or_else(windows_kits_compiler)
}

fn on_path(program: &str) -> Option<PathBuf> {
    env::split_paths(&env::var_os("PATH")?)
        .map(|folder| folder.join(program))
        .find(|candidate| candidate.is_file())
}

fn windows_kits_compiler() -> Option<PathBuf> {
    let host = match env::var("HOST").ok()?.split('-').next()? {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        _ => "x86",
    };
    let kits = PathBuf::from(env::var_os("ProgramFiles(x86)")?)
        .join("Windows Kits")
        .join("10")
        .join("bin");
    let mut compilers: Vec<(Vec<u32>, PathBuf)> = fs::read_dir(kits)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let release = entry
                .file_name()
                .to_str()?
                .split('.')
                .map(|part| part.parse().ok())
                .collect::<Option<Vec<u32>>>()?;
            let compiler = entry.path().join(host).join("rc.exe");
            compiler.is_file().then_some((release, compiler))
        })
        .collect();
    compilers.sort();
    compilers.pop().map(|(_, compiler)| compiler)
}
