<p align="center">
  <img src="docs/images/title.svg" alt="GitKrab" height="64">
</p>

<p align="center">
  <img src="assets/brand/mark/gitkrab-256.png" alt="GitKrab logo" width="160">
</p>

<p align="center">GitKrab is a fast desktop Git client with a visual commit graph, built with Rust and GPUI.</p>

![The commit graph with its branches and tags, and every label of a commit listed on hover](docs/images/graph.png)

## Features

- A commit graph with branches, tags and remotes
- Staging by file or by hunk, commit and amend
- A merge tool that resolves conflicts side by side
- Branch, merge, rebase (also interactively), cherry-pick, stash and tag
- Fetch, pull and push
- Diffs, blame and file history

| Merge conflicts | Staging and commit | Interactive rebase |
| --- | --- | --- |
| ![Both versions of a conflicted file side by side, with the merged result below](docs/images/merge-tool.png) | ![A diff with its hunk actions, next to the staged files and the commit form](docs/images/commit.png) | ![Commits picked, squashed and reworded before a rebase](docs/images/rebase.png) |

## Install

Every [release](../../releases) offers the files below. GitKrab needs Git on every system.

**Debian and Ubuntu** (amd64 and arm64): download the `.deb` for your architecture, then run

```bash
sudo apt install ./gitkrab_<version>_<architecture>.deb
```

**Windows** (10 and 11, x64): run `GitKrab-<version>-x64-setup.exe`. The installer is not signed, so SmartScreen asks for a confirmation: More info, then Run anyway.

**macOS** (11 and later): open `GitKrab-<version>.dmg` and drag GitKrab to Applications. The app is not signed with a Developer ID: the first time, macOS refuses to open it, then System Settings, Privacy & Security, Open Anyway lets it start.

**Docker** (Linux desktop with X11 or Wayland):

```bash
docker compose up --build
```

## Open a repository from a terminal

```bash
gitkrab .
gitkrab ~/code/some/repository
```

GitKrab shows the repository in the profile that already has it open. Otherwise it asks in which profile to open it, or opens it right away when there is only one profile. A GitKrab that is already running takes the request and comes to the front, and the terminal is free again at once.

The `.deb` installs `gitkrab` in `/usr/bin` and the Windows installer adds GitKrab to the PATH (an option checked by default, for terminals opened after the installation). On macOS, link `/Applications/GitKrab.app/Contents/MacOS/gitkrab` into a folder of your PATH. On Windows, a GitKrab running as administrator cannot take requests from a terminal that is not, so a second GitKrab starts.

## Build from source

With a recent stable [Rust](https://rustup.rs) and, on Debian or Ubuntu, these libraries:

```bash
sudo apt install pkg-config libfontconfig-dev libfreetype-dev libwayland-dev libxcb1-dev libxkbcommon-x11-dev
cargo build --release --locked
./target/release/gitkrab
```

[packaging/README.md](packaging/README.md) explains how the packages are built.
