# Packages

Pushing a version tag to GitHub runs `.github/workflows/build.yml`. It publishes the release of
the tag with its notes, attaches these files to it and pushes the Docker image `gitkrab` to the
GitHub container registry of the repository owner, with the version and `latest` tags:

| File | System |
| --- | --- |
| `gitkrab_<version>_amd64.deb`, `gitkrab_<version>_arm64.deb` | Debian and Ubuntu |
| `GitKrab-<version>-x64-setup.exe` | Windows 10 and 11, x64 |
| `GitKrab-<version>.dmg` | macOS 11 and later, Apple silicon and Intel |

The Linux packages are built in a Debian 12 container, the installer on `windows-latest` and the
disk image on `macos-latest`. A pull request that changes the packaging builds every file without
publishing anything. `packaging/release-notes.py` writes the notes from the `feat` and `fix` merges
since the previous version.

The Gitea workflow in `.gitea/workflows/build.yml` does the same on Gitea. There, the Windows
installer and the macOS disk image are built only once the repository variables `WINDOWS_RUNNER`
and `MACOS_RUNNER` hold the label of a runner on that system. A Windows runner needs Git, Node.js,
Rust for MSVC, the Windows SDK and Inno Setup 6.3 or later. A macOS runner needs Git, Node.js, Rust
with rustup, Python 3 and the Xcode command line tools.

GitKrab needs Git on every system.

## Debian and Ubuntu

With `dpkg-dev` installed:

```bash
cargo build --release --locked
packaging/linux/build-deb.sh 1.0.0 amd64 target/release/gitkrab dist
sudo apt install ./dist/gitkrab_1.0.0_amd64.deb
```

## Windows

With Rust for MSVC, the Windows SDK and Inno Setup:

```powershell
powershell -ExecutionPolicy Bypass -File packaging\windows\build-installer.ps1 -Version 1.0.0 -Output dist
```

The installer is not signed, so SmartScreen asks for a confirmation: More info, then Run anyway.

## macOS

With Rust and the Xcode command line tools:

```bash
rustup target add aarch64-apple-darwin x86_64-apple-darwin
packaging/macos/build-dmg.sh 1.0.0 dist
```

The application is not signed with a Developer ID: the first time, macOS refuses to open it,
then System Settings, Privacy & Security, Open Anyway lets it start.
