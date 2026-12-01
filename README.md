<img src="assets/brand/gitkrab-256.png" alt="GitKrab logo" width="128">

# GitKrab

A Git client built with Rust and GPUI.

## Run with Docker
```bash
docker compose up --build
```

## Install
Each [release](https://github.com/enzodjabali/GitKrab/releases) offers packages for Debian and Ubuntu on amd64 and arm64, a Windows installer and a macOS disk image.
On Debian and Ubuntu, download the `.deb` for your architecture, then run `sudo apt install ./gitkrab_<version>_<architecture>.deb`.
[packaging/README.md](packaging/README.md) explains how the packages are built.
