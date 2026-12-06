# GitKrab

<p align="center">
  <img src="assets/brand/mark/gitkrab-256.png" alt="GitKrab logo" width="160">
</p>

GitKrab is a fast desktop Git client with a visual commit graph, built with Rust and GPUI.

![The commit graph with its branches and tags, and every label of a commit listed on hover](docs/images/graph.png)

## Features

- A commit graph that shows branches, merges, tags and remotes at a glance
- Stage files or hunks, commit, amend and undo
- Diffs, blame and file history, with image and PDF previews
- Branch, merge, rebase (also interactively), cherry-pick, revert, stash and tag
- Fetch, pull and push, with automatic fetching and credential prompts
- Profiles, each with its own Git identity and open repositories
- Dark and light themes

| Diff | Image preview | Changes |
| --- | --- | --- |
| ![A side by side diff of a commit](docs/images/diff.png) | ![The versions of an image before and after a commit](docs/images/image-preview.png) | ![Unstaged and staged changes ready to commit](docs/images/changes.png) |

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
