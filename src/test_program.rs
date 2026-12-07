use std::path::Path;
use std::process::Command;

const PROGRAM_MODE: &str = "755";

pub fn install_program(path: &Path, script: &str) {
    let name = path.file_name().unwrap().to_string_lossy();
    let source = path.with_file_name(format!(".{name}.source"));
    std::fs::write(&source, script).unwrap();
    let status = Command::new("install")
        .args(["-m", PROGRAM_MODE])
        .arg(&source)
        .arg(path)
        .status()
        .unwrap();
    std::fs::remove_file(&source).unwrap();
    assert!(
        status.success(),
        "{} could not be installed",
        path.display()
    );
}
