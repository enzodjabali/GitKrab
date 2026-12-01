use std::ffi::OsString;
use std::fmt::Display;
use std::fs::File;
use std::io::{Cursor, Read, Seek, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use gpui_kit::{DevicePixels, SvgRenderer, SvgSize, size};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits, RgbaImage};

use crate::brand::APP_ID;
use crate::file_kind::FileKind;

const PNG: &str = "image/png";
const COPIED_FILES: &str = "x-special/gnome-copied-files";
const RECHECK: Duration = Duration::from_secs(5);
const ANSWER_DEADLINE: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(10);
const IMAGE_MEMORY_LIMIT: u64 = 512 * 1024 * 1024;
const DRAWING_SIDE_LIMIT: f32 = 8192.;
const URI_SAFE: &[u8] = b"/-._~";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    WlCopy,
    Xclip,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Support {
    Ready(Tool),
    Missing { package: &'static str },
}

impl Tool {
    fn program(self) -> &'static str {
        match self {
            Tool::WlCopy => "wl-copy",
            Tool::Xclip => "xclip",
        }
    }

    fn arguments(self, mime: &str) -> Vec<&str> {
        match self {
            Tool::WlCopy => vec!["--type", mime],
            Tool::Xclip => vec!["-selection", "clipboard", "-target", mime, "-in"],
        }
    }
}

struct Session {
    wayland: bool,
    x11: bool,
    path: OsString,
}

impl Session {
    fn current() -> Self {
        let set = |name| std::env::var_os(name).is_some_and(|value| !value.is_empty());
        Self {
            wayland: set("WAYLAND_DISPLAY"),
            x11: set("DISPLAY"),
            path: std::env::var_os("PATH").unwrap_or_default(),
        }
    }

    fn support(&self) -> Support {
        if self.wayland && self.has(Tool::WlCopy) {
            Support::Ready(Tool::WlCopy)
        } else if self.x11 && self.has(Tool::Xclip) {
            Support::Ready(Tool::Xclip)
        } else if self.wayland {
            Support::Missing {
                package: "wl-clipboard",
            }
        } else {
            Support::Missing { package: "xclip" }
        }
    }

    fn has(&self, tool: Tool) -> bool {
        std::env::split_paths(&self.path).any(|folder| is_program(&folder.join(tool.program())))
    }
}

fn is_program(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}

pub fn support() -> Support {
    static CHECKED: Mutex<Option<(Instant, Support)>> = Mutex::new(None);
    let mut checked = CHECKED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((at, support)) = *checked
        && at.elapsed() < RECHECK
    {
        return support;
    }
    let support = Session::current().support();
    *checked = Some((Instant::now(), support));
    support
}

pub fn put_image(bytes: Vec<u8>, path: &str, svg_renderer: &SvgRenderer) -> Result<(), String> {
    let tool = ready_tool()?;
    put(tool, PNG, png(bytes, path, svg_renderer)?)
}

pub fn put_file(path: &Path) -> Result<(), String> {
    put(ready_tool()?, COPIED_FILES, copied_file(path))
}

fn ready_tool() -> Result<Tool, String> {
    match support() {
        Support::Ready(tool) => Ok(tool),
        Support::Missing { package } => Err(format!(
            "Copying images and files needs the {package} package"
        )),
    }
}

fn put(tool: Tool, mime: &str, data: Vec<u8>) -> Result<(), String> {
    let mut command = Command::new(tool.program());
    command.args(tool.arguments(mime));
    hand_over(command, tool.program(), data, ANSWER_DEADLINE)
}

fn hand_over(
    mut command: Command,
    program: &str,
    data: Vec<u8>,
    deadline: Duration,
) -> Result<(), String> {
    let not_run = |error: std::io::Error| format!("{program} could not be run: {error}");
    let mut errors = scratch_file().map_err(not_run)?;
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(errors.try_clone().map_err(not_run)?)
        .spawn()
        .map_err(not_run)?;
    let writer = child
        .stdin
        .take()
        .map(|mut stdin| std::thread::spawn(move || stdin.write_all(&data)));
    let status = wait(&mut child, deadline).map_err(not_run)?;
    let written = writer.map_or(Ok(()), |writer| {
        writer
            .join()
            .unwrap_or_else(|_| Err(std::io::ErrorKind::BrokenPipe.into()))
    });
    match (status, written) {
        (None, _) => Err(format!("{program} did not answer, nothing was copied")),
        (Some(status), _) if !status.success() => Err(format!(
            "{program} could not copy it: {}",
            reported(&mut errors).unwrap_or_else(|| status.to_string())
        )),
        (Some(_), Err(error)) => Err(format!("{program} could not receive the data: {error}")),
        (Some(_), Ok(())) => Ok(()),
    }
}

fn wait(child: &mut Child, deadline: Duration) -> std::io::Result<Option<ExitStatus>> {
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        if started.elapsed() >= deadline {
            let _ = child.kill();
            child.wait()?;
            return Ok(None);
        }
        std::thread::sleep(POLL);
    }
}

fn scratch_file() -> std::io::Result<File> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let path = std::env::temp_dir().join(format!(
        "{APP_ID}-clipboard-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let file = File::options()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)?;
    std::fs::remove_file(&path)?;
    Ok(file)
}

fn reported(errors: &mut File) -> Option<String> {
    let mut text = String::new();
    errors.rewind().ok()?;
    errors.read_to_string(&mut text).ok()?;
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

fn copied_file(path: &Path) -> Vec<u8> {
    format!("copy\n{}", file_uri(path)).into_bytes()
}

fn file_uri(path: &Path) -> String {
    let mut uri = String::from("file://");
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || URI_SAFE.contains(&byte) {
            uri.push(char::from(byte));
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri
}

fn png(bytes: Vec<u8>, path: &str, svg_renderer: &SvgRenderer) -> Result<Vec<u8>, String> {
    let unreadable = |error: &dyn Display| format!("This image could not be copied: {error}");
    match FileKind::of(path, &bytes) {
        FileKind::Image(ImageFormat::Png) => Ok(bytes),
        FileKind::Image(format) => png_of_image(&bytes, format).map_err(|error| unreadable(&error)),
        FileKind::Svg => png_of_drawing(&bytes, svg_renderer).map_err(|error| unreadable(&error)),
        FileKind::Pdf | FileKind::Other => {
            Err("This version is not an image that can be copied".to_string())
        }
    }
}

fn png_of_image(bytes: &[u8], format: ImageFormat) -> image::ImageResult<Vec<u8>> {
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = Limits::default();
    limits.max_alloc = Some(IMAGE_MEMORY_LIMIT);
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    let orientation = decoder.orientation()?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    if matches!(
        image,
        DynamicImage::ImageRgb32F(_) | DynamicImage::ImageRgba32F(_)
    ) {
        image = DynamicImage::ImageRgba16(image.to_rgba16());
    }
    encode(&image)
}

fn png_of_drawing(bytes: &[u8], svg_renderer: &SvgRenderer) -> Result<Vec<u8>, String> {
    let natural = usvg::Tree::from_data(bytes, &usvg::Options::default())
        .map_err(|error| error.to_string())?
        .size();
    let scale = (DRAWING_SIDE_LIMIT / natural.width().max(natural.height())).min(1.);
    let target = size(
        DevicePixels((natural.width() * scale).round().max(1.) as i32),
        DevicePixels((natural.height() * scale).round().max(1.) as i32),
    );
    let parsed = svg_renderer
        .parse_svg(bytes)
        .map_err(|error| error.to_string())?;
    let rendered = svg_renderer
        .render_parsed(&parsed, SvgSize::ExactSize(target))
        .map_err(|error| error.to_string())?;
    let rendered_size = rendered.size(0);
    let mut pixels = rendered.as_bytes(0).unwrap_or_default().to_vec();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let image = RgbaImage::from_raw(
        rendered_size.width.0 as u32,
        rendered_size.height.0 as u32,
        pixels,
    )
    .ok_or_else(|| "the drawing could not be rendered".to_string())?;
    encode(&DynamicImage::ImageRgba8(image)).map_err(|error| error.to_string())
}

fn encode(image: &DynamicImage) -> image::ImageResult<Vec<u8>> {
    let mut png = Vec::new();
    image.write_to(&mut Cursor::new(&mut png), ImageFormat::Png)?;
    Ok(png)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::Arc;

    fn session(wayland: bool, x11: bool, folders: &[&Path]) -> Session {
        Session {
            wayland,
            x11,
            path: std::env::join_paths(folders).unwrap(),
        }
    }

    fn scratch_folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!(
            "{APP_ID}-clipboard-{name}-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn install(folder: &Path, name: &str, script: &str) -> PathBuf {
        let program = folder.join(name);
        std::fs::write(&program, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        program
    }

    #[test]
    fn picks_the_tool_of_the_running_session() {
        let both = scratch_folder("both");
        install(&both, "wl-copy", "true");
        install(&both, "xclip", "true");
        let x11_only = scratch_folder("x11-only");
        install(&x11_only, "xclip", "true");
        let empty = scratch_folder("none");
        std::fs::write(empty.join("wl-copy"), "not a program").unwrap();

        assert_eq!(
            session(true, true, &[&both]).support(),
            Support::Ready(Tool::WlCopy)
        );
        assert_eq!(
            session(false, true, &[&both]).support(),
            Support::Ready(Tool::Xclip)
        );
        assert_eq!(
            session(true, true, &[&empty, &x11_only]).support(),
            Support::Ready(Tool::Xclip)
        );
        assert_eq!(
            session(true, false, &[&empty, &x11_only]).support(),
            Support::Missing {
                package: "wl-clipboard"
            }
        );
        assert_eq!(
            session(false, true, &[&empty]).support(),
            Support::Missing { package: "xclip" }
        );
        for folder in [both, x11_only, empty] {
            let _ = std::fs::remove_dir_all(folder);
        }
    }

    #[test]
    fn asks_each_tool_for_the_clipboard_and_the_type() {
        assert_eq!(Tool::WlCopy.arguments(PNG), ["--type", "image/png"]);
        assert_eq!(
            Tool::Xclip.arguments(COPIED_FILES),
            [
                "-selection",
                "clipboard",
                "-target",
                "x-special/gnome-copied-files",
                "-in"
            ]
        );
    }

    #[test]
    fn hands_the_data_over_and_waits_for_the_tool() {
        let folder = scratch_folder("hand-over");
        let received = folder.join("received");
        let program = install(
            &folder,
            "wl-copy",
            &format!("echo \"$@\" > {0}.arguments; cat > {0}", received.display()),
        );
        let data: Vec<u8> = (0..300_000).map(|index| (index % 251) as u8).collect();
        let mut command = Command::new(&program);
        command.args(Tool::WlCopy.arguments(PNG));

        hand_over(command, "wl-copy", data.clone(), ANSWER_DEADLINE).unwrap();

        assert_eq!(std::fs::read(&received).unwrap(), data);
        assert_eq!(
            std::fs::read_to_string(received.with_extension("arguments")).unwrap(),
            "--type image/png\n"
        );
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn reports_what_the_tool_complained_about() {
        let folder = scratch_folder("complaint");
        let program = install(
            &folder,
            "xclip",
            "echo 'Error: Can not open display: :0' >&2; exit 1",
        );

        let error = hand_over(
            Command::new(&program),
            "xclip",
            b"data".to_vec(),
            ANSWER_DEADLINE,
        )
        .unwrap_err();

        assert_eq!(
            error,
            "xclip could not copy it: Error: Can not open display: :0"
        );
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn does_not_wait_for_the_copy_the_tool_leaves_in_the_background() {
        let folder = scratch_folder("background");
        let program = install(&folder, "xclip", "cat > /dev/null; sleep 10 &");
        let started = Instant::now();

        hand_over(
            Command::new(&program),
            "xclip",
            b"data".to_vec(),
            ANSWER_DEADLINE,
        )
        .unwrap();

        assert!(started.elapsed() < Duration::from_secs(5));
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn stops_a_tool_that_never_answers() {
        let folder = scratch_folder("silent");
        let program = install(&folder, "wl-copy", "exec sleep 30");
        let started = Instant::now();

        let error = hand_over(
            Command::new(&program),
            "wl-copy",
            vec![0; 1_000_000],
            Duration::from_millis(200),
        )
        .unwrap_err();

        assert_eq!(error, "wl-copy did not answer, nothing was copied");
        assert!(started.elapsed() < Duration::from_secs(5));
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn reports_a_tool_that_cannot_be_found() {
        let error = hand_over(
            Command::new("/nonexistent/wl-copy"),
            "wl-copy",
            Vec::new(),
            ANSWER_DEADLINE,
        )
        .unwrap_err();

        assert!(error.starts_with("wl-copy could not be run"), "{error}");
    }

    #[test]
    fn names_a_copied_file_the_way_file_managers_paste_it() {
        assert_eq!(
            String::from_utf8(copied_file(Path::new("/tmp/app-1/ab12/dist/package.zip"))).unwrap(),
            "copy\nfile:///tmp/app-1/ab12/dist/package.zip"
        );
        assert_eq!(
            file_uri(Path::new("/tmp/Résumé final #2 (copy)%.pdf")),
            "file:///tmp/R%C3%A9sum%C3%A9%20final%20%232%20%28copy%29%25.pdf"
        );
    }

    fn decoded(png: &[u8]) -> RgbaImage {
        image::load_from_memory_with_format(png, ImageFormat::Png)
            .unwrap()
            .into_rgba8()
    }

    fn encoded(image: &RgbaImage, format: ImageFormat) -> Vec<u8> {
        let mut bytes = Vec::new();
        DynamicImage::ImageRgba8(image.clone())
            .to_rgb8()
            .write_to(&mut Cursor::new(&mut bytes), format)
            .unwrap();
        bytes
    }

    #[test]
    fn copies_images_as_png() {
        let renderer = SvgRenderer::new(Arc::new(()));
        let mut picture = RgbaImage::new(3, 2);
        picture.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
        let original_png = encoded(&picture, ImageFormat::Png);

        assert_eq!(
            png(original_png.clone(), "logo.png", &renderer).unwrap(),
            original_png
        );
        for (name, format) in [
            ("photo.bmp", ImageFormat::Bmp),
            ("photo.tiff", ImageFormat::Tiff),
        ] {
            let converted = decoded(&png(encoded(&picture, format), name, &renderer).unwrap());
            assert_eq!(converted.dimensions(), (3, 2), "{name}");
            assert_eq!(converted.get_pixel(0, 0).0, [255, 0, 0, 255], "{name}");
            assert_eq!(converted.get_pixel(2, 1).0, [0, 0, 0, 255], "{name}");
        }
    }

    #[test]
    fn copies_drawings_as_png() {
        let renderer = SvgRenderer::new(Arc::new(()));
        let drawing = br#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><rect width="20" height="20" fill="blue"/></svg>"#;

        let converted = decoded(&png(drawing.to_vec(), "badge.svg", &renderer).unwrap());

        assert_eq!(converted.dimensions(), (40, 20));
        assert_eq!(converted.get_pixel(5, 5).0, [0, 0, 255, 255]);
        assert_eq!(converted.get_pixel(30, 5).0[3], 0);
    }

    #[test]
    fn refuses_to_copy_other_files_as_images() {
        let renderer = SvgRenderer::new(Arc::new(()));

        let error = png(b"PK\x03\x04zip".to_vec(), "dist/package.zip", &renderer).unwrap_err();

        assert_eq!(error, "This version is not an image that can be copied");
    }
}
