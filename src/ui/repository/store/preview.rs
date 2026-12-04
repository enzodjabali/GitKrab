use std::io::Cursor;
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::{
    AppContext, ClipboardItem, Context, DevicePixels, Image, RenderImage, SvgRenderer, SvgSize,
    Task, size,
};
use image::{
    DynamicImage, Frame, ImageBuffer, ImageDecoder, ImageFormat, ImageReader, Limits, Pixel,
    RgbaImage,
};
use pic_scale::{
    ImageSize, ImageStore, ImageStoreMut, PicScaleError, Resampling, ResamplingFunction, Scaler,
};

use crate::brand::APP_ID;
use crate::file_kind::{FileKind, format_size};
use crate::git::{
    ChangeKind, Commit, FileChange, FileVersion, Repository, SaveTarget, Stash, VersionBytes,
};
use crate::pdf::Document;
#[cfg(target_os = "linux")]
use crate::system_clipboard::{put_file, put_image};

use super::{DiffSource, RepositoryStore, StoreEvent};

const IMAGE_MEMORY_LIMIT: u64 = 512 * 1024 * 1024;
const DOWNSCALING: ResamplingFunction = ResamplingFunction::Lanczos3;
const STASH_UNTRACKED_PARENT: usize = 2;
const COPY_LIMIT: u64 = 64 * 1024 * 1024;

const CLIPBOARD_HOLDS_IMAGES: bool = cfg!(any(target_os = "macos", target_os = "windows"));

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VersionSide {
    Before,
    After,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipboardForm {
    Text,
    Image,
    File,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CopySupport {
    pub images: bool,
    pub files: bool,
    pub missing_package: Option<&'static str>,
}

impl CopySupport {
    pub fn form(self, content: &PreviewContent) -> Option<ClipboardForm> {
        match content {
            PreviewContent::Unreadable(_) => None,
            PreviewContent::Image(_) if self.images => Some(ClipboardForm::Image),
            PreviewContent::Image(_) => None,
            _ if self.files => Some(ClipboardForm::File),
            _ => None,
        }
    }
}

#[cfg(target_os = "linux")]
pub fn copy_support() -> CopySupport {
    use crate::system_clipboard::Support;
    match crate::system_clipboard::support() {
        Support::Ready(_) => CopySupport {
            images: true,
            files: true,
            missing_package: None,
        },
        Support::Missing { package } => CopySupport {
            images: false,
            files: false,
            missing_package: Some(package),
        },
    }
}

#[cfg(not(target_os = "linux"))]
pub fn copy_support() -> CopySupport {
    CopySupport {
        images: CLIPBOARD_HOLDS_IMAGES,
        files: false,
        missing_package: None,
    }
}

#[cfg(not(target_os = "linux"))]
fn put_image(_: Vec<u8>, _: &str, _: &SvgRenderer) -> Result<(), String> {
    Err("Images cannot be copied here".to_string())
}

#[cfg(not(target_os = "linux"))]
fn put_file(_: &std::path::Path) -> Result<(), String> {
    Err("Files cannot be copied here".to_string())
}

#[derive(Clone, Copy, Debug)]
pub(super) struct PreviewLimits {
    bytes: u64,
    pixels: u64,
    image_side: u32,
    drawing_side: u32,
    pages: usize,
}

impl PreviewLimits {
    pub(super) const DEFAULT: Self = Self {
        bytes: 64 * 1024 * 1024,
        pixels: 50_000_000,
        image_side: 2048,
        drawing_side: 3072,
        pages: 1000,
    };
}

pub struct FilePreview {
    pub before: Option<PreviewSide>,
    pub after: Option<PreviewSide>,
}

pub struct PreviewSide {
    pub version: FileVersion,
    pub size: u64,
    pub description: String,
    pub content: PreviewContent,
}

pub enum PreviewContent {
    Image(PreviewImage),
    Document(Arc<Document>),
    Binary,
    TooLarge,
    Unreadable(String),
}

pub struct PreviewImage {
    pub image: Arc<RenderImage>,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PreviewVersions {
    pub before: Option<FileVersion>,
    pub after: Option<FileVersion>,
}

impl PreviewVersions {
    pub fn get(&self, side: VersionSide) -> Option<&FileVersion> {
        match side {
            VersionSide::Before => self.before.as_ref(),
            VersionSide::After => self.after.as_ref(),
        }
    }
}

impl FilePreview {
    pub fn sides(&self) -> impl Iterator<Item = &PreviewSide> {
        self.before.iter().chain(&self.after)
    }

    pub fn images(&self) -> impl Iterator<Item = &Arc<RenderImage>> {
        self.sides().filter_map(|side| match &side.content {
            PreviewContent::Image(image) => Some(&image.image),
            _ => None,
        })
    }

    pub fn shows_images(&self) -> bool {
        self.images().next().is_some()
    }

    pub fn shows_documents(&self) -> bool {
        self.sides()
            .any(|side| matches!(side.content, PreviewContent::Document(_)))
    }

    pub(super) fn versions(&self) -> PreviewVersions {
        PreviewVersions {
            before: self.before.as_ref().map(|side| side.version.clone()),
            after: self.after.as_ref().map(|side| side.version.clone()),
        }
    }

    pub(super) fn load(
        repository: &Repository,
        versions: PreviewVersions,
        svg_renderer: &SvgRenderer,
        limits: PreviewLimits,
    ) -> Self {
        let load = |version| PreviewSide::load(repository, version, svg_renderer, limits);
        Self {
            before: versions.before.map(load),
            after: versions.after.map(load),
        }
    }
}

impl PreviewSide {
    fn load(
        repository: &Repository,
        version: FileVersion,
        svg_renderer: &SvgRenderer,
        limits: PreviewLimits,
    ) -> Self {
        let path = version.path.clone();
        let (size, description, content) = match repository.read_version(&version, limits.bytes) {
            Ok(VersionBytes {
                size,
                bytes: Some(bytes),
            }) => {
                let kind = FileKind::of(&path, &bytes);
                let description = kind.description(&path, &bytes);
                let content = match kind {
                    FileKind::Image(format) => decode_image(&bytes, format, limits),
                    FileKind::Svg => decode_drawing(&bytes, svg_renderer, limits),
                    FileKind::Pdf => read_document(bytes, limits),
                    FileKind::Other => PreviewContent::Binary,
                };
                (size, description, content)
            }
            Ok(VersionBytes { size, bytes: None }) => {
                let content = match FileKind::from_path(&path) {
                    FileKind::Image(_) | FileKind::Svg | FileKind::Pdf => PreviewContent::TooLarge,
                    FileKind::Other => PreviewContent::Binary,
                };
                (size, FileKind::Other.description(&path, &[]), content)
            }
            Err(error) => (
                0,
                FileKind::Other.description(&path, &[]),
                PreviewContent::Unreadable(format!("This version could not be read: {error}")),
            ),
        };
        Self {
            version,
            size,
            description,
            content,
        }
    }
}

impl PreviewVersions {
    pub(super) fn of(
        change: &FileChange,
        source: &DiffSource,
        commit: Option<&Commit>,
        stash: Option<&Stash>,
        head: Option<&str>,
    ) -> Option<Self> {
        match (source, commit, stash) {
            (DiffSource::Commit(_), Some(_), Some(stash)) => {
                Some(match stash.parents.get(STASH_UNTRACKED_PARENT) {
                    Some(untracked) if change.kind == ChangeKind::Untracked => {
                        Self::of_commit(change, None, untracked)
                    }
                    _ => Self::of_commit(change, first_parent(&stash.parents), &stash.id),
                })
            }
            (DiffSource::Commit(_), Some(commit), None) => Some(Self::of_commit(
                change,
                first_parent(&commit.parents),
                &commit.id,
            )),
            (DiffSource::Staged, _, _) => Some(Self::of_staged(change, head)),
            (DiffSource::Unstaged, _, _) => Some(Self::of_unstaged(change)),
            _ => None,
        }
    }

    fn of_commit(change: &FileChange, base: Option<&str>, target: &str) -> Self {
        Self {
            before: base
                .filter(|_| has_before(change))
                .map(|base| FileVersion::in_commit(base, before_path(change))),
            after: has_after(change).then(|| FileVersion::in_commit(target, &change.path)),
        }
    }

    fn of_staged(change: &FileChange, head: Option<&str>) -> Self {
        Self {
            before: head
                .filter(|_| has_before(change))
                .map(|head| FileVersion::in_commit(head, before_path(change))),
            after: has_after(change).then(|| FileVersion::in_index(&change.path)),
        }
    }

    fn of_unstaged(change: &FileChange) -> Self {
        Self {
            before: has_before(change).then(|| FileVersion::in_index(before_path(change))),
            after: has_after(change).then(|| FileVersion::in_working_tree(&change.path)),
        }
    }
}

fn first_parent(parents: &[impl AsRef<str>]) -> Option<&str> {
    parents.first().map(AsRef::as_ref)
}

fn has_before(change: &FileChange) -> bool {
    !matches!(change.kind, ChangeKind::Added | ChangeKind::Untracked)
}

fn has_after(change: &FileChange) -> bool {
    change.kind != ChangeKind::Deleted
}

fn before_path(change: &FileChange) -> &str {
    change.old_path.as_deref().unwrap_or(&change.path)
}

fn decode_image(bytes: &[u8], format: ImageFormat, limits: PreviewLimits) -> PreviewContent {
    match read_image(bytes, format, limits) {
        Ok(Some(image)) => PreviewContent::Image(image),
        Ok(None) => PreviewContent::TooLarge,
        Err(error) => unreadable_image(error),
    }
}

fn read_document(bytes: Vec<u8>, limits: PreviewLimits) -> PreviewContent {
    match Document::read(bytes, limits.pages) {
        Ok(document) => PreviewContent::Document(Arc::new(document)),
        Err(message) => PreviewContent::Unreadable(message),
    }
}

fn unreadable_image(error: impl std::fmt::Display) -> PreviewContent {
    PreviewContent::Unreadable(format!("This image could not be read: {error}"))
}

fn read_image(
    bytes: &[u8],
    format: ImageFormat,
    limits: PreviewLimits,
) -> Result<Option<PreviewImage>, Box<dyn std::error::Error>> {
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut decoding = Limits::default();
    decoding.max_alloc = Some(IMAGE_MEMORY_LIMIT);
    reader.limits(decoding);
    let mut decoder = reader.into_decoder()?;
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) > limits.pixels {
        return Ok(None);
    }
    let orientation = decoder.orientation()?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    let (width, height) = (image.width(), image.height());
    let mut pixels = downscale(image, shown_size(width, height, limits.image_side))?;
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Ok(Some(PreviewImage {
        image: Arc::new(RenderImage::new(vec![Frame::new(pixels)])),
        width,
        height,
    }))
}

fn shown_size(width: u32, height: u32, longest_side: u32) -> (u32, u32) {
    let longest = width.max(height);
    if longest <= longest_side {
        return (width, height);
    }
    let scale = f64::from(longest_side) / f64::from(longest);
    let scaled = |side: u32| ((f64::from(side) * scale).round() as u32).max(1);
    (scaled(width), scaled(height))
}

fn downscale(image: DynamicImage, (width, height): (u32, u32)) -> Result<RgbaImage, PicScaleError> {
    if (image.width(), image.height()) == (width, height) {
        return Ok(image.into_rgba8());
    }
    let source = ImageSize::new(image.width() as usize, image.height() as usize);
    let target = ImageSize::new(width as usize, height as usize);
    let scaler = Scaler::new(DOWNSCALING);
    let sixteen_bits = u16::BITS as usize;
    let shown: DynamicImage = match image {
        DynamicImage::ImageLuma8(pixels) => {
            resample(&pixels, &*scaler.plan_planar_resampling(source, target)?)?.into()
        }
        DynamicImage::ImageLumaA8(pixels) => resample(
            &pixels,
            &*scaler.plan_gray_alpha_resampling(source, target, true)?,
        )?
        .into(),
        DynamicImage::ImageRgb8(pixels) => {
            resample(&pixels, &*scaler.plan_rgb_resampling(source, target)?)?.into()
        }
        DynamicImage::ImageRgba8(pixels) => resample(
            &pixels,
            &*scaler.plan_rgba_resampling(source, target, true)?,
        )?
        .into(),
        DynamicImage::ImageLuma16(pixels) => resample(
            &pixels,
            &*scaler.plan_planar_resampling16(source, target, sixteen_bits)?,
        )?
        .into(),
        DynamicImage::ImageLumaA16(pixels) => resample(
            &pixels,
            &*scaler.plan_gray_alpha_resampling16(source, target, true, sixteen_bits)?,
        )?
        .into(),
        DynamicImage::ImageRgb16(pixels) => resample(
            &pixels,
            &*scaler.plan_rgb_resampling16(source, target, sixteen_bits)?,
        )?
        .into(),
        DynamicImage::ImageRgba16(pixels) => resample(
            &pixels,
            &*scaler.plan_rgba_resampling16(source, target, true, sixteen_bits)?,
        )?
        .into(),
        DynamicImage::ImageRgb32F(pixels) => {
            resample(&pixels, &*scaler.plan_rgb_resampling_f32(source, target)?)?.into()
        }
        DynamicImage::ImageRgba32F(pixels) => resample(
            &pixels,
            &*scaler.plan_rgba_resampling_f32(source, target, true)?,
        )?
        .into(),
        other => other.thumbnail_exact(width, height),
    };
    Ok(shown.into_rgba8())
}

fn resample<P: Pixel, const N: usize>(
    pixels: &ImageBuffer<P, Vec<P::Subpixel>>,
    plan: &Resampling<P::Subpixel, N>,
) -> Result<ImageBuffer<P, Vec<P::Subpixel>>, PicScaleError>
where
    P::Subpixel: std::fmt::Debug,
{
    let (source, target) = (plan.source_size(), plan.target_size());
    let mut shown = ImageBuffer::new(target.width as u32, target.height as u32);
    let mut store = ImageStoreMut::from_slice(&mut shown, target.width, target.height)?;
    store.bit_depth = 8 * size_of::<P::Subpixel>();
    plan.resample(
        &ImageStore::from_slice(pixels, source.width, source.height)?,
        &mut store,
    )?;
    Ok(shown)
}

fn decode_drawing(
    bytes: &[u8],
    svg_renderer: &SvgRenderer,
    limits: PreviewLimits,
) -> PreviewContent {
    let natural = match usvg::Tree::from_data(bytes, &usvg::Options::default()) {
        Ok(tree) => tree.size(),
        Err(error) => return unreadable_image(error),
    };
    let (width, height) = (natural.width(), natural.height());
    let scale = (limits.drawing_side as f32 / width.max(height)).min(2.);
    let target = size(
        DevicePixels((width * scale).round().max(1.) as i32),
        DevicePixels((height * scale).round().max(1.) as i32),
    );
    let parsed = match svg_renderer.parse_svg(bytes) {
        Ok(parsed) => parsed,
        Err(error) => return unreadable_image(error),
    };
    match svg_renderer.render_parsed(&parsed, SvgSize::ExactSize(target)) {
        Ok(image) => PreviewContent::Image(PreviewImage {
            image,
            width: width.round().max(1.) as u32,
            height: height.round().max(1.) as u32,
        }),
        Err(error) => unreadable_image(error),
    }
}

fn copy_version(
    repository: &Repository,
    version: &FileVersion,
    form: ClipboardForm,
    svg_renderer: &SvgRenderer,
) -> Result<Option<ClipboardItem>, String> {
    match form {
        ClipboardForm::Text => clipboard_item(repository, version, form, COPY_LIMIT).map(Some),
        ClipboardForm::Image if CLIPBOARD_HOLDS_IMAGES => {
            clipboard_item(repository, version, form, COPY_LIMIT).map(Some)
        }
        ClipboardForm::Image => {
            let bytes = read_for_copy(repository, version, COPY_LIMIT)?;
            put_image(bytes, &version.path, svg_renderer).map(|()| None)
        }
        ClipboardForm::File => {
            let copy = repository
                .export_copy(version, &opened_files_folder())
                .map_err(|error| format!("This version could not be copied: {error}"))?;
            put_file(&copy).map(|()| None)
        }
    }
}

fn read_for_copy(
    repository: &Repository,
    version: &FileVersion,
    limit: u64,
) -> Result<Vec<u8>, String> {
    match repository.read_version(version, limit) {
        Ok(VersionBytes {
            bytes: Some(bytes), ..
        }) => Ok(bytes),
        Ok(VersionBytes { size, bytes: None }) => Err(format!(
            "This version is too large to be copied ({})",
            format_size(size)
        )),
        Err(error) => Err(format!("This version could not be read: {error}")),
    }
}

fn clipboard_item(
    repository: &Repository,
    version: &FileVersion,
    form: ClipboardForm,
    limit: u64,
) -> Result<ClipboardItem, String> {
    let bytes = read_for_copy(repository, version, limit)?;
    match form {
        ClipboardForm::Text => Ok(ClipboardItem::new_string(
            String::from_utf8_lossy(&bytes).into_owned(),
        )),
        ClipboardForm::Image => match clipboard_format(FileKind::of(&version.path, &bytes)) {
            Some(format) => Ok(ClipboardItem::new_image(&Image::from_bytes(format, bytes))),
            None => Err("This version is not an image that can be copied".to_string()),
        },
        ClipboardForm::File => Err("This version cannot be copied as a file here".to_string()),
    }
}

fn clipboard_format(kind: FileKind) -> Option<gpui_kit::ImageFormat> {
    use gpui_kit::ImageFormat as Clipboard;
    match kind {
        FileKind::Image(ImageFormat::Png) => Some(Clipboard::Png),
        FileKind::Image(ImageFormat::Jpeg) => Some(Clipboard::Jpeg),
        FileKind::Image(ImageFormat::Gif) => Some(Clipboard::Gif),
        FileKind::Image(ImageFormat::WebP) => Some(Clipboard::Webp),
        FileKind::Image(ImageFormat::Bmp) => Some(Clipboard::Bmp),
        FileKind::Image(ImageFormat::Ico) => Some(Clipboard::Ico),
        FileKind::Image(ImageFormat::Tiff) => Some(Clipboard::Tiff),
        FileKind::Svg => Some(Clipboard::Svg),
        FileKind::Image(_) | FileKind::Pdf | FileKind::Other => None,
    }
}

fn save_version(
    repository: &Repository,
    version: &FileVersion,
    target: SaveTarget,
) -> Result<PathBuf, String> {
    repository
        .save_version(version, target)
        .map_err(|error| format!("The copy could not be saved: {error}"))
}

pub fn opened_files_folder() -> PathBuf {
    std::env::temp_dir().join(format!("{APP_ID}-{}", std::process::id()))
}

pub fn forget_opened_files() {
    let _ = std::fs::remove_dir_all(opened_files_folder());
}

impl RepositoryStore {
    pub fn open_file_version(&mut self, version: FileVersion, cx: &mut Context<Self>) {
        let repository = self.repository.clone();
        cx.spawn(async move |store, cx| {
            let exported = cx
                .background_spawn(async move {
                    repository.export_version(&version, &opened_files_folder())
                })
                .await;
            store
                .update(cx, |_, cx| match exported {
                    Ok(path) => cx.open_with_system(&path),
                    Err(error) => cx.emit(StoreEvent::Failed(
                        format!("The file could not be opened: {error}").into(),
                    )),
                })
                .ok();
        })
        .detach();
    }

    pub fn copy_file_version(
        &mut self,
        version: FileVersion,
        form: ClipboardForm,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        let repository = self.repository.clone();
        let svg_renderer = cx.svg_renderer();
        cx.spawn(async move |store, cx| {
            let copied = cx
                .background_spawn(async move {
                    copy_version(&repository, &version, form, &svg_renderer)
                })
                .await;
            store
                .update(cx, |_, cx| match copied {
                    Ok(Some(item)) => {
                        cx.write_to_clipboard(item);
                        true
                    }
                    Ok(None) => true,
                    Err(message) => {
                        cx.emit(StoreEvent::Failed(message.into()));
                        false
                    }
                })
                .unwrap_or(false)
        })
    }

    pub fn save_file_version(
        &mut self,
        version: FileVersion,
        target: SaveTarget,
        cx: &mut Context<Self>,
    ) {
        let repository = self.repository.clone();
        cx.spawn(async move |store, cx| {
            let saved = cx
                .background_spawn(async move { save_version(&repository, &version, target) })
                .await;
            store
                .update(cx, |_, cx| match saved {
                    Ok(path) => cx.emit(StoreEvent::Succeeded(
                        format!("Saved a copy as {}", path.display()).into(),
                    )),
                    Err(message) => cx.emit(StoreEvent::Failed(message.into())),
                })
                .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::SharedStrings;
    use crate::git::test_support::TestRepository;
    use crate::pdf::sample;

    const RED: [u8; 4] = [255, 0, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 128];

    fn change(path: &str, old_path: Option<&str>, kind: ChangeKind) -> FileChange {
        FileChange {
            path: path.to_string(),
            old_path: old_path.map(str::to_string),
            kind,
        }
    }

    fn encoded(image: impl Into<DynamicImage>) -> Vec<u8> {
        let mut bytes = Vec::new();
        image
            .into()
            .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
            .unwrap();
        bytes
    }

    fn png(width: u32, height: u32, color: [u8; 4]) -> Vec<u8> {
        encoded(image::RgbaImage::from_pixel(
            width,
            height,
            image::Rgba(color),
        ))
    }

    fn commit_bytes(test: &TestRepository, path: &str, content: &[u8], message: &str) -> Commit {
        test.write_bytes(path, content);
        test.git(&["add", "--all"]);
        test.git(&["commit", "--quiet", "--message", message]);
        head_commit(test, "HEAD")
    }

    fn head_commit(test: &TestRepository, revision: &str) -> Commit {
        test.repository
            .log(&[revision.to_string()], 0, 1, &mut SharedStrings::default())
            .unwrap()
            .remove(0)
    }

    fn load_with(
        test: &TestRepository,
        versions: Option<PreviewVersions>,
        limits: PreviewLimits,
    ) -> FilePreview {
        let svg_renderer = SvgRenderer::new(Arc::new(()));
        FilePreview::load(
            &test.repository,
            versions.expect("the source has versions to compare"),
            &svg_renderer,
            limits,
        )
    }

    fn load(test: &TestRepository, versions: Option<PreviewVersions>) -> FilePreview {
        load_with(test, versions, PreviewLimits::DEFAULT)
    }

    fn image_size(side: Option<&PreviewSide>) -> Option<(u32, u32)> {
        match &side?.content {
            PreviewContent::Image(image) => Some((image.width, image.height)),
            _ => None,
        }
    }

    fn in_commit(change: &FileChange, commit: &Commit) -> Option<PreviewVersions> {
        PreviewVersions::of(
            change,
            &DiffSource::Commit(commit.id.to_string()),
            Some(commit),
            None,
            None,
        )
    }

    #[test]
    fn loads_both_versions_of_an_image_changed_in_a_commit() {
        let test = TestRepository::new();
        commit_bytes(&test, "assets/logo.png", &png(4, 3, RED), "Add the logo");
        let commit = commit_bytes(&test, "assets/logo.png", &png(8, 6, BLUE), "Grow the logo");
        let modified = change("assets/logo.png", None, ChangeKind::Modified);

        let preview = load(&test, in_commit(&modified, &commit));

        assert_eq!(image_size(preview.before.as_ref()), Some((4, 3)));
        assert_eq!(image_size(preview.after.as_ref()), Some((8, 6)));
        let after = preview.after.as_ref().unwrap();
        assert_eq!(after.description, "PNG image");
        assert_eq!(after.size, png(8, 6, BLUE).len() as u64);
        assert_eq!(preview.images().count(), 2);
    }

    #[test]
    fn loads_the_index_and_the_working_tree_for_staged_and_unstaged_images() {
        let test = TestRepository::new();
        let head = commit_bytes(&test, "logo.png", &png(2, 2, RED), "Add the logo");
        test.write_bytes("logo.png", &png(3, 3, RED));
        test.git(&["add", "logo.png"]);
        test.write_bytes("logo.png", &png(5, 5, RED));
        let modified = change("logo.png", None, ChangeKind::Modified);

        let staged = load(
            &test,
            PreviewVersions::of(&modified, &DiffSource::Staged, None, None, Some(&head.id)),
        );
        let unstaged = load(
            &test,
            PreviewVersions::of(&modified, &DiffSource::Unstaged, None, None, None),
        );

        assert_eq!(image_size(staged.before.as_ref()), Some((2, 2)));
        assert_eq!(image_size(staged.after.as_ref()), Some((3, 3)));
        assert_eq!(image_size(unstaged.before.as_ref()), Some((3, 3)));
        assert_eq!(image_size(unstaged.after.as_ref()), Some((5, 5)));
    }

    #[test]
    fn shows_only_the_old_version_of_a_deleted_image() {
        let test = TestRepository::new();
        commit_bytes(&test, "old.png", &png(2, 2, RED), "Add the image");
        commit_bytes(&test, "kept.png", &png(6, 6, RED), "Add another image");
        test.git(&["rm", "--quiet", "old.png"]);
        test.git(&["commit", "--quiet", "--message", "Remove the image"]);
        let removal = head_commit(&test, "HEAD");
        std::fs::remove_file(test.repository.root().join("kept.png")).unwrap();

        let committed = load(
            &test,
            in_commit(&change("old.png", None, ChangeKind::Deleted), &removal),
        );
        let unstaged = load(
            &test,
            PreviewVersions::of(
                &change("kept.png", None, ChangeKind::Deleted),
                &DiffSource::Unstaged,
                None,
                None,
                None,
            ),
        );

        assert_eq!(image_size(committed.before.as_ref()), Some((2, 2)));
        assert!(committed.after.is_none());
        assert_eq!(image_size(unstaged.before.as_ref()), Some((6, 6)));
        assert!(unstaged.after.is_none());
    }

    #[test]
    fn reads_the_untracked_images_of_a_stash() {
        let test = TestRepository::new();
        commit_bytes(&test, "logo.png", &png(2, 2, RED), "Add the logo");
        test.write_bytes("logo.png", &png(4, 4, RED));
        test.write_bytes("new.png", &png(7, 7, BLUE));
        test.repository.stash_push("Images").unwrap();
        let stash = test.repository.stashes().unwrap().remove(0);
        let commit = head_commit(&test, &stash.id);
        let source = DiffSource::Commit(stash.id.clone());
        let versions = |change: &FileChange| {
            PreviewVersions::of(change, &source, Some(&commit), Some(&stash), None)
        };

        let modified = load(
            &test,
            versions(&change("logo.png", None, ChangeKind::Modified)),
        );
        let untracked = load(
            &test,
            versions(&change("new.png", None, ChangeKind::Untracked)),
        );

        assert_eq!(image_size(modified.before.as_ref()), Some((2, 2)));
        assert_eq!(image_size(modified.after.as_ref()), Some((4, 4)));
        assert!(untracked.before.is_none());
        assert_eq!(image_size(untracked.after.as_ref()), Some((7, 7)));
    }

    #[test]
    fn has_nothing_to_compare_for_a_conflict() {
        let conflicted = change("logo.png", None, ChangeKind::Conflicted);

        assert_eq!(
            PreviewVersions::of(&conflicted, &DiffSource::Conflict, None, None, Some("head")),
            None
        );
    }

    #[test]
    fn reads_the_pages_of_both_versions_of_a_document() {
        let test = TestRepository::new();
        commit_bytes(
            &test,
            "docs/manual.pdf",
            &sample::document(3),
            "Add the manual",
        );
        let commit = commit_bytes(&test, "docs/manual.pdf", &sample::document(4), "Extend it");

        let preview = load(
            &test,
            in_commit(
                &change("docs/manual.pdf", None, ChangeKind::Modified),
                &commit,
            ),
        );
        let pages = |side: Option<&PreviewSide>| match &side?.content {
            PreviewContent::Document(document) => Some(document.page_count),
            _ => None,
        };

        assert!(preview.shows_documents());
        assert_eq!(pages(preview.before.as_ref()), Some(3));
        assert_eq!(pages(preview.after.as_ref()), Some(4));
        assert_eq!(preview.after.as_ref().unwrap().description, "PDF document");
        let too_large = load_with(
            &test,
            in_commit(
                &change("docs/manual.pdf", None, ChangeKind::Modified),
                &commit,
            ),
            PreviewLimits {
                bytes: 100,
                ..PreviewLimits::DEFAULT
            },
        );
        assert!(matches!(
            too_large.after.unwrap().content,
            PreviewContent::TooLarge
        ));
    }

    #[test]
    fn describes_other_binary_files_without_decoding_them() {
        let test = TestRepository::new();
        let commit = commit_bytes(&test, "dist/package.zip", b"PK\x03\x04\x00\x00", "Add");

        let preview = load(
            &test,
            in_commit(
                &change("dist/package.zip", None, ChangeKind::Added),
                &commit,
            ),
        );

        let after = preview.after.as_ref().unwrap();
        assert!(matches!(after.content, PreviewContent::Binary));
        assert_eq!(after.description, "ZIP archive");
        assert_eq!(after.size, 6);
        assert!(!preview.shows_images());
    }

    #[test]
    fn renders_a_drawing_at_its_own_size() {
        let test = TestRepository::new();
        let drawing = br##"<svg xmlns="http://www.w3.org/2000/svg" width="30" height="20"><rect width="30" height="20" fill="#08f"/></svg>"##;
        let commit = commit_bytes(&test, "badge.svg", drawing, "Add the badge");

        let preview = load(
            &test,
            in_commit(&change("badge.svg", None, ChangeKind::Added), &commit),
        );

        assert_eq!(image_size(preview.after.as_ref()), Some((30, 20)));
        assert_eq!(preview.after.as_ref().unwrap().description, "SVG image");
    }

    #[test]
    fn reports_an_image_that_cannot_be_decoded() {
        let test = TestRepository::new();
        let mut broken = png(4, 4, RED);
        broken.truncate(30);
        let commit = commit_bytes(&test, "broken.png", &broken, "Add a broken image");

        let preview = load(
            &test,
            in_commit(&change("broken.png", None, ChangeKind::Added), &commit),
        );

        assert!(matches!(
            preview.after.unwrap().content,
            PreviewContent::Unreadable(_)
        ));
    }

    #[test]
    fn stops_at_the_size_and_pixel_limits() {
        let test = TestRepository::new();
        test.write_bytes("large.png", &png(64, 64, RED));
        test.write_bytes("large.zip", &[b'P'; 4096]);
        let commit = commit_bytes(&test, "small.png", &png(8, 8, RED), "Add files");
        let side = |path: &str, limits: PreviewLimits| {
            load_with(
                &test,
                in_commit(&change(path, None, ChangeKind::Added), &commit),
                limits,
            )
            .after
            .unwrap()
        };
        let few_bytes = PreviewLimits {
            bytes: 200,
            ..PreviewLimits::DEFAULT
        };
        let few_pixels = PreviewLimits {
            pixels: 1000,
            ..PreviewLimits::DEFAULT
        };
        let small_texture = PreviewLimits {
            image_side: 16,
            ..PreviewLimits::DEFAULT
        };

        let over_bytes = side("large.png", few_bytes);
        assert!(matches!(over_bytes.content, PreviewContent::TooLarge));
        assert_eq!(over_bytes.size, png(64, 64, RED).len() as u64);
        assert_eq!(over_bytes.description, "PNG image");
        assert!(matches!(
            side("large.zip", few_bytes).content,
            PreviewContent::Binary
        ));
        assert!(matches!(
            side("large.png", few_pixels).content,
            PreviewContent::TooLarge
        ));
        assert_eq!(
            image_size(Some(&side("small.png", few_pixels))),
            Some((8, 8))
        );
        let PreviewContent::Image(scaled) = side("large.png", small_texture).content else {
            panic!("the image is shown");
        };
        assert_eq!((scaled.width, scaled.height), (64, 64));
        assert_eq!(
            scaled.image.size(0),
            size(DevicePixels(16), DevicePixels(16))
        );
    }

    #[test]
    fn fits_the_longest_side_and_keeps_the_aspect_ratio() {
        assert_eq!(shown_size(6000, 4000, 2048), (2048, 1365));
        assert_eq!(shown_size(4000, 6000, 2048), (1365, 2048));
        assert_eq!(shown_size(3000, 3000, 2048), (2048, 2048));
        assert_eq!(shown_size(2049, 1025, 2048), (2048, 1024));
        assert_eq!(shown_size(20000, 3, 2048), (2048, 1));
        assert_eq!(shown_size(2048, 1536, 2048), (2048, 1536));
        assert_eq!(shown_size(640, 480, 2048), (640, 480));
    }

    #[test]
    fn downscales_large_images_without_darkening_their_colors() {
        let limits = PreviewLimits {
            image_side: 32,
            ..PreviewLimits::DEFAULT
        };
        let read = |image: DynamicImage| {
            read_image(&encoded(image), ImageFormat::Png, limits)
                .unwrap()
                .expect("the image is shown")
        };
        let pixels = |image: &PreviewImage| -> Vec<[u8; 4]> {
            image.image.as_bytes(0).unwrap().as_chunks::<4>().0.to_vec()
        };

        let opaque = read(image::RgbImage::from_pixel(96, 48, image::Rgb([10, 200, 30])).into());
        let cut_out = read(
            image::RgbaImage::from_fn(48, 96, |_, y| {
                image::Rgba(if y < 48 { [255; 4] } else { [0; 4] })
            })
            .into(),
        );

        assert_eq!((opaque.width, opaque.height), (96, 48));
        assert_eq!(
            opaque.image.size(0),
            size(DevicePixels(32), DevicePixels(16))
        );
        assert!(
            pixels(&opaque)
                .iter()
                .all(|pixel| *pixel == [30, 200, 10, 255])
        );
        assert_eq!((cut_out.width, cut_out.height), (48, 96));
        assert_eq!(
            cut_out.image.size(0),
            size(DevicePixels(16), DevicePixels(32))
        );
        let edge: Vec<[u8; 4]> = pixels(&cut_out)
            .into_iter()
            .filter(|pixel| (1..255).contains(&pixel[3]))
            .collect();
        assert!(!edge.is_empty());
        assert!(
            edge.iter()
                .flat_map(|pixel| &pixel[..3])
                .all(|channel| *channel >= 250)
        );
    }

    #[test]
    fn downscales_every_pixel_type_in_its_own_depth() {
        let source = DynamicImage::from(image::RgbaImage::from_pixel(
            96,
            48,
            image::Rgba([10, 200, 30, 128]),
        ));
        let pixel_types: Vec<DynamicImage> = vec![
            source.to_luma8().into(),
            source.to_luma_alpha8().into(),
            source.to_rgb8().into(),
            source.to_rgba8().into(),
            source.to_luma16().into(),
            source.to_luma_alpha16().into(),
            source.to_rgb16().into(),
            source.to_rgba16().into(),
            source.to_rgb32f().into(),
            source.to_rgba32f().into(),
        ];

        for image in pixel_types {
            let color = image.color();
            let expected = image.to_rgba8().get_pixel(0, 0).0;
            let shown = downscale(image, (32, 16)).unwrap();

            assert_eq!(shown.dimensions(), (32, 16), "{color:?}");
            assert!(
                shown.pixels().all(|pixel| pixel
                    .0
                    .iter()
                    .zip(expected)
                    .all(|(channel, wanted)| channel.abs_diff(wanted) <= 2)),
                "{color:?}"
            );
        }
    }

    #[test]
    fn renders_large_drawings_sharper_than_images() {
        let test = TestRepository::new();
        let drawing = br##"<svg xmlns="http://www.w3.org/2000/svg" width="1500" height="100"><rect width="1500" height="100" fill="#08f"/></svg>"##;
        let commit = commit_bytes(&test, "banner.svg", drawing, "Add the banner");

        let preview = load(
            &test,
            in_commit(&change("banner.svg", None, ChangeKind::Added), &commit),
        );

        let PreviewContent::Image(banner) = &preview.after.as_ref().unwrap().content else {
            panic!("the drawing is shown");
        };
        assert_eq!((banner.width, banner.height), (1500, 100));
        assert_eq!(
            banner.image.size(0),
            size(DevicePixels(3000), DevicePixels(200))
        );
    }

    fn copied(test: &TestRepository, version: FileVersion, form: ClipboardForm) -> ClipboardItem {
        clipboard_item(&test.repository, &version, form, COPY_LIMIT).unwrap()
    }

    #[test]
    fn copies_the_exact_text_of_each_version() {
        let test = TestRepository::new();
        let first = test.commit_file("src/app.txt", "one\r\ntwo\n", "Add the app");
        test.commit_file("src/app.txt", "one\nthree\n", "Edit the app");
        test.write("src/app.txt", "working copy\n");
        let text = |version| copied(&test, version, ClipboardForm::Text).text();

        assert_eq!(
            text(FileVersion::in_commit(&first, "src/app.txt")).as_deref(),
            Some("one\r\ntwo\n")
        );
        assert_eq!(
            text(FileVersion::in_index("src/app.txt")).as_deref(),
            Some("one\nthree\n")
        );
        assert_eq!(
            text(FileVersion::in_working_tree("src/app.txt")).as_deref(),
            Some("working copy\n")
        );
    }

    #[test]
    fn copies_an_image_as_an_image() {
        let test = TestRepository::new();
        let first = commit_bytes(&test, "logo.png", &png(4, 3, RED), "Add the logo");
        commit_bytes(&test, "logo.png", &png(8, 6, BLUE), "Grow the logo");
        let drawing = br#"<svg xmlns="http://www.w3.org/2000/svg" width="3" height="2"/>"#;
        commit_bytes(&test, "badge.svg", drawing, "Add the badge");

        let logo = copied(
            &test,
            FileVersion::in_commit(&first.id, "logo.png"),
            ClipboardForm::Image,
        );
        let badge = copied(
            &test,
            FileVersion::in_index("badge.svg"),
            ClipboardForm::Image,
        );

        let [gpui_kit::ClipboardEntry::Image(image)] = logo.entries() else {
            panic!("the logo is copied as an image");
        };
        assert_eq!(image.format, gpui_kit::ImageFormat::Png);
        assert_eq!(image.bytes, png(4, 3, RED));
        let [gpui_kit::ClipboardEntry::Image(image)] = badge.entries() else {
            panic!("the badge is copied as an image");
        };
        assert_eq!(image.format, gpui_kit::ImageFormat::Svg);
    }

    #[test]
    fn copies_what_the_clipboard_of_the_system_can_hold() {
        let picture = || {
            PreviewContent::Image(PreviewImage {
                image: Arc::new(RenderImage::new(vec![Frame::new(image::RgbaImage::new(
                    1, 1,
                ))])),
                width: 1,
                height: 1,
            })
        };
        let everything = CopySupport {
            images: true,
            files: true,
            missing_package: None,
        };
        let images_only = CopySupport {
            files: false,
            ..everything
        };
        let nothing = CopySupport {
            images: false,
            files: false,
            missing_package: Some("wl-clipboard"),
        };

        assert_eq!(everything.form(&picture()), Some(ClipboardForm::Image));
        assert_eq!(
            everything.form(&PreviewContent::Binary),
            Some(ClipboardForm::File)
        );
        assert_eq!(
            everything.form(&PreviewContent::TooLarge),
            Some(ClipboardForm::File)
        );
        assert_eq!(
            everything.form(&PreviewContent::Unreadable("broken".to_string())),
            None
        );
        assert_eq!(images_only.form(&picture()), Some(ClipboardForm::Image));
        assert_eq!(images_only.form(&PreviewContent::Binary), None);
        assert_eq!(nothing.form(&picture()), None);
        assert_eq!(nothing.form(&PreviewContent::TooLarge), None);
    }

    #[test]
    fn explains_why_a_version_cannot_be_copied() {
        let test = TestRepository::new();
        test.commit_file("notes.txt", &"x".repeat(100), "Add the notes");
        commit_bytes(
            &test,
            "dist/package.zip",
            b"PK\x03\x04\x00",
            "Add the package",
        );
        let failure = |path: &str, form, limit| {
            clipboard_item(
                &test.repository,
                &FileVersion::in_commit("HEAD", path),
                form,
                limit,
            )
            .unwrap_err()
        };

        assert_eq!(
            failure("notes.txt", ClipboardForm::Text, 10),
            "This version is too large to be copied (100 bytes)"
        );
        assert_eq!(
            failure("dist/package.zip", ClipboardForm::Image, COPY_LIMIT),
            "This version is not an image that can be copied"
        );
        assert!(
            failure("gone.txt", ClipboardForm::Text, COPY_LIMIT)
                .starts_with("This version could not be read")
        );
    }

    #[test]
    fn saves_a_version_without_replacing_a_file_in_a_chosen_folder() {
        let test = TestRepository::new();
        let first = commit_bytes(&test, "dist/package.zip", b"PK first", "Add the package");
        commit_bytes(
            &test,
            "dist/package.zip",
            b"PK second",
            "Rebuild the package",
        );
        let folder = test.repository.root().join("saved");
        std::fs::create_dir_all(&folder).unwrap();
        let old = FileVersion::in_commit(&first.id, "dist/package.zip");
        let new = FileVersion::in_commit("HEAD", "dist/package.zip");

        let into_folder = save_version(&test.repository, &old, SaveTarget::Folder(folder.clone()));
        let again = save_version(&test.repository, &new, SaveTarget::Folder(folder.clone()));
        let chosen = save_version(
            &test.repository,
            &new,
            SaveTarget::File(folder.join("chosen.zip")),
        );

        assert_eq!(into_folder, Ok(folder.join("package.zip")));
        assert_eq!(again, Ok(folder.join("package (2).zip")));
        assert_eq!(chosen, Ok(folder.join("chosen.zip")));
        assert_eq!(
            std::fs::read(folder.join("package.zip")).unwrap(),
            b"PK first"
        );
        assert_eq!(
            std::fs::read(folder.join("package (2).zip")).unwrap(),
            b"PK second"
        );
        assert!(
            save_version(
                &test.repository,
                &FileVersion::in_commit("HEAD", "gone.zip"),
                SaveTarget::Folder(folder),
            )
            .unwrap_err()
            .starts_with("The copy could not be saved")
        );
    }

    #[test]
    fn compares_a_commit_with_its_parent() {
        let modified = change("logo.png", None, ChangeKind::Modified);
        let renamed = change("new.png", Some("old.png"), ChangeKind::Renamed);
        let added = change("logo.png", None, ChangeKind::Added);
        let deleted = change("logo.png", None, ChangeKind::Deleted);

        assert_eq!(
            PreviewVersions::of_commit(&modified, Some("parent"), "commit"),
            PreviewVersions {
                before: Some(FileVersion::in_commit("parent", "logo.png")),
                after: Some(FileVersion::in_commit("commit", "logo.png")),
            }
        );
        assert_eq!(
            PreviewVersions::of_commit(&renamed, Some("parent"), "commit").before,
            Some(FileVersion::in_commit("parent", "old.png"))
        );
        assert_eq!(
            PreviewVersions::of_commit(&added, Some("parent"), "commit"),
            PreviewVersions {
                before: None,
                after: Some(FileVersion::in_commit("commit", "logo.png")),
            }
        );
        assert_eq!(
            PreviewVersions::of_commit(&deleted, Some("parent"), "commit"),
            PreviewVersions {
                before: Some(FileVersion::in_commit("parent", "logo.png")),
                after: None,
            }
        );
        assert_eq!(
            PreviewVersions::of_commit(&modified, None, "root").before,
            None
        );
    }

    #[test]
    fn compares_staged_changes_with_head_and_unstaged_ones_with_the_index() {
        let modified = change("logo.png", None, ChangeKind::Modified);
        let untracked = change("new.png", None, ChangeKind::Untracked);
        let deleted = change("logo.png", None, ChangeKind::Deleted);

        assert_eq!(
            PreviewVersions::of_staged(&modified, Some("head")),
            PreviewVersions {
                before: Some(FileVersion::in_commit("head", "logo.png")),
                after: Some(FileVersion::in_index("logo.png")),
            }
        );
        assert_eq!(PreviewVersions::of_staged(&modified, None).before, None);
        assert_eq!(
            PreviewVersions::of_unstaged(&modified),
            PreviewVersions {
                before: Some(FileVersion::in_index("logo.png")),
                after: Some(FileVersion::in_working_tree("logo.png")),
            }
        );
        assert_eq!(
            PreviewVersions::of_unstaged(&untracked),
            PreviewVersions {
                before: None,
                after: Some(FileVersion::in_working_tree("new.png")),
            }
        );
        assert_eq!(PreviewVersions::of_unstaged(&deleted).after, None);
    }
}
