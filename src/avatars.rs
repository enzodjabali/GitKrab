mod cache;
mod remote;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpui_kit::{App, AppContext, Global, RenderImage};
use image::imageops::FilterType;
use image::{DynamicImage, Frame, ImageDecoder, ImageFormat, ImageReader, Limits, RgbaImage};

use crate::brand::APP_NAME;
use crate::settings::{ProfileId, SettingsStore, config_directory};
use crate::version::VERSION;
use cache::{Cached, DiskCache};
pub use remote::Forge;
use remote::{Fetch, HttpFetch, Outcome, Resolver, normalized_email};

pub const STORED_SIDE: u32 = 128;
const SMALL_SIDE: u32 = 40;
const LARGE_SIDE: u32 = 80;
const SMALL_DIAMETER_LIMIT: f32 = 24.;
const FILE_SIZE_LIMIT: u64 = 40 * 1024 * 1024;
const DECODING_MEMORY_LIMIT: u64 = 512 * 1024 * 1024;
const STORED_PREFIX: &str = "avatar-";
const STORED_EXTENSION: &str = ".png";
pub const IMAGE_EXTENSIONS: [&str; 6] = ["png", "jpg", "jpeg", "gif", "webp", "bmp"];
const CACHE_DIRECTORY: &str = "avatar-cache";
const WORKERS: usize = 4;
pub const ACCEPTED_FORMATS: [ImageFormat; 5] = [
    ImageFormat::Png,
    ImageFormat::Jpeg,
    ImageFormat::Gif,
    ImageFormat::WebP,
    ImageFormat::Bmp,
];
const UNSUPPORTED_IMAGE: &str = "Choose a PNG, JPEG, GIF, WebP or BMP image";

#[derive(Clone)]
pub struct AvatarImages {
    small: Arc<RenderImage>,
    large: Arc<RenderImage>,
}

impl AvatarImages {
    pub fn from_square(image: &RgbaImage) -> Self {
        let scaled = |side: u32| {
            render_image(image::imageops::resize(
                image,
                side,
                side,
                FilterType::Lanczos3,
            ))
        };
        Self {
            small: scaled(SMALL_SIDE),
            large: scaled(LARGE_SIDE),
        }
    }

    pub fn for_diameter(&self, diameter: f32) -> &Arc<RenderImage> {
        if diameter <= SMALL_DIAMETER_LIMIT {
            &self.small
        } else {
            &self.large
        }
    }

    fn release(self, cx: &mut App) {
        cx.drop_image(self.small, None);
        cx.drop_image(self.large, None);
    }
}

#[derive(Clone)]
pub struct ProcessedAvatar {
    png: Arc<[u8]>,
    pub images: AvatarImages,
}

#[derive(Clone, Default)]
pub enum AvatarChange {
    #[default]
    Keep,
    Remove,
    Replace(ProcessedAvatar),
}

impl AvatarChange {
    pub fn apply(self, profile: ProfileId, cx: &mut App) {
        let avatar = match self {
            AvatarChange::Keep => return,
            AvatarChange::Remove => None,
            AvatarChange::Replace(avatar) => Some(AvatarStore::keep(profile, avatar, cx)),
        };
        let replaced =
            SettingsStore::update(cx, |settings| settings.set_profile_avatar(profile, avatar));
        if let Some(replaced) = replaced {
            AvatarStore::forget(replaced, cx);
        }
    }
}

pub fn read_avatar_file(path: &Path) -> Result<ProcessedAvatar, String> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(FILE_SIZE_LIMIT + 1).read_to_end(&mut bytes))
        .map_err(|error| format!("The image could not be read: {error}"))?;
    if bytes.len() as u64 > FILE_SIZE_LIMIT {
        return Err("The image is too large".to_string());
    }
    let decoded = decode(&bytes, &ACCEPTED_FORMATS)?;
    let square = square(&decoded, STORED_SIDE);
    let png = encode_png(&square).map_err(|error| error.to_string())?;
    Ok(ProcessedAvatar {
        png: png.into(),
        images: AvatarImages::from_square(&square),
    })
}

pub fn decode(bytes: &[u8], accepted: &[ImageFormat]) -> Result<DynamicImage, String> {
    let reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|error| error.to_string())?;
    if !reader
        .format()
        .is_some_and(|format| accepted.contains(&format))
    {
        return Err(UNSUPPORTED_IMAGE.to_string());
    }
    let mut reader = reader;
    let mut limits = Limits::default();
    limits.max_alloc = Some(DECODING_MEMORY_LIMIT);
    reader.limits(limits);
    let mut decoder = reader
        .into_decoder()
        .map_err(|error| format!("The image could not be read: {error}"))?;
    let orientation = decoder
        .orientation()
        .map_err(|error| format!("The image could not be read: {error}"))?;
    let mut image = DynamicImage::from_decoder(decoder)
        .map_err(|error| format!("The image could not be read: {error}"))?;
    image.apply_orientation(orientation);
    Ok(image)
}

pub fn square(image: &DynamicImage, side: u32) -> RgbaImage {
    let (width, height) = (image.width(), image.height());
    let edge = width.min(height).max(1);
    let cropped = image.crop_imm(
        width.saturating_sub(edge) / 2,
        height.saturating_sub(edge) / 2,
        edge,
        edge,
    );
    if edge == side {
        cropped.into_rgba8()
    } else {
        cropped
            .resize_exact(side, side, FilterType::Lanczos3)
            .into_rgba8()
    }
}

pub fn encode_png(image: &RgbaImage) -> image::ImageResult<Vec<u8>> {
    let mut png = Vec::new();
    image.write_to(&mut Cursor::new(&mut png), ImageFormat::Png)?;
    Ok(png)
}

fn render_image(mut pixels: RgbaImage) -> Arc<RenderImage> {
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Arc::new(RenderImage::new(vec![Frame::new(pixels)]))
}

fn load_stored(path: &Path) -> Option<AvatarImages> {
    images_from_png(&std::fs::read(path).ok()?)
}

fn images_from_png(png: &[u8]) -> Option<AvatarImages> {
    let decoded = decode(png, &[ImageFormat::Png]).ok()?;
    Some(AvatarImages::from_square(&square(&decoded, STORED_SIDE)))
}

fn stored_path(file: &str) -> Option<PathBuf> {
    let ours = file.starts_with(STORED_PREFIX)
        && file.ends_with(STORED_EXTENSION)
        && !file.contains(['/', '\\'])
        && !file.contains("..");
    ours.then(|| config_directory().join(file))
}

fn stored_name(profile: ProfileId) -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis());
    format!("{STORED_PREFIX}{profile}-{millis}{STORED_EXTENSION}")
}

pub fn same_email(left: &str, right: &str) -> bool {
    left.trim().eq_ignore_ascii_case(right.trim())
}

#[derive(Clone, Copy)]
pub struct AuthorOrigin<'a> {
    pub forge: Option<&'a Forge>,
    pub commit: &'a str,
}

struct Lookup {
    email: String,
    forge: Option<Forge>,
    commit: String,
}

enum Resolved {
    Found(AvatarImages),
    Missing,
    Retry(Duration),
    Skipped,
}

enum Attempt {
    Pending,
    Settled,
    RetryAt(Instant),
}

type AttemptKey = (String, Option<Forge>);

fn look_up(lookup: &Lookup, resolver: &Resolver<impl Fetch>, cache: &DiskCache) -> Resolved {
    let now = SystemTime::now();
    let forge = lookup.forge.as_ref();
    match cache.read(&lookup.email, forge, now) {
        Some(Cached::Found(png)) => {
            if let Some(images) = images_from_png(&png) {
                return Resolved::Found(images);
            }
        }
        Some(Cached::Missing) => return Resolved::Missing,
        None => {}
    }
    match resolver.resolve(&lookup.email, forge, Some(&lookup.commit), now) {
        Outcome::Found(image) => {
            let square = square(&image, STORED_SIDE);
            if let Ok(png) = encode_png(&square) {
                cache.keep_found(&lookup.email, &png);
            }
            Resolved::Found(AvatarImages::from_square(&square))
        }
        Outcome::Missing => {
            cache.keep_missing(&lookup.email, forge);
            Resolved::Missing
        }
        Outcome::Unsure(after) => Resolved::Retry(after),
    }
}

fn serve(
    waiting: async_channel::Receiver<Lookup>,
    answers: async_channel::Sender<(Lookup, Resolved)>,
    resolver: Arc<Resolver<HttpFetch>>,
    cache: DiskCache,
    enabled: Arc<AtomicBool>,
) {
    while let Ok(lookup) = waiting.recv_blocking() {
        let resolved = if enabled.load(Ordering::Relaxed) {
            look_up(&lookup, &resolver, &cache)
        } else {
            Resolved::Skipped
        };
        if answers.send_blocking((lookup, resolved)).is_err() {
            break;
        }
    }
}

fn shows_remote_avatars(cx: &App) -> bool {
    cx.has_global::<SettingsStore>() && SettingsStore::preferences(cx).show_remote_avatars
}

pub struct AvatarStore {
    profile_images: HashMap<String, Option<AvatarImages>>,
    requested: RefCell<HashSet<String>>,
    requests: async_channel::Sender<String>,
    remote_images: HashMap<String, AvatarImages>,
    attempts: RefCell<HashMap<AttemptKey, Attempt>>,
    lookups: async_channel::Sender<Lookup>,
}

impl Global for AvatarStore {}

impl AvatarStore {
    fn new() -> (
        Self,
        async_channel::Receiver<String>,
        async_channel::Receiver<Lookup>,
    ) {
        let (requests, received) = async_channel::unbounded::<String>();
        let (lookups, waiting) = async_channel::unbounded::<Lookup>();
        let store = Self {
            profile_images: HashMap::new(),
            requested: RefCell::default(),
            requests,
            remote_images: HashMap::new(),
            attempts: RefCell::default(),
            lookups,
        };
        (store, received, waiting)
    }

    pub fn init(cx: &mut App) {
        let (store, received, waiting) = Self::new();
        let (answers, answered) = async_channel::unbounded::<(Lookup, Resolved)>();
        let enabled = Arc::new(AtomicBool::new(shows_remote_avatars(cx)));
        let cache = DiskCache::new(config_directory().join(CACHE_DIRECTORY));
        let resolver = Arc::new(Resolver::new(HttpFetch::new(
            format!("{APP_NAME}/{VERSION}"),
            enabled.clone(),
        )));
        for _ in 0..WORKERS {
            let (waiting, answers, resolver, cache, enabled) = (
                waiting.clone(),
                answers.clone(),
                resolver.clone(),
                cache.clone(),
                enabled.clone(),
            );
            std::thread::Builder::new()
                .name("avatars".to_string())
                .spawn(move || serve(waiting, answers, resolver, cache, enabled))
                .ok();
        }
        cx.background_spawn(async move { cache.prune(SystemTime::now()) })
            .detach();
        cx.observe_global::<SettingsStore>(move |cx| {
            enabled.store(shows_remote_avatars(cx), Ordering::Relaxed);
        })
        .detach();
        cx.set_global(store);
        cx.spawn(async move |cx| {
            while let Ok((lookup, resolved)) = answered.recv().await {
                cx.update(|cx| Self::receive(lookup, resolved, cx));
            }
        })
        .detach();
        cx.spawn(async move |cx| {
            while let Ok(file) = received.recv().await {
                let path = stored_path(&file);
                let images = cx
                    .background_spawn(async move { path.as_deref().and_then(load_stored) })
                    .await;
                cx.update(|cx| {
                    cx.global_mut::<Self>().profile_images.insert(file, images);
                    cx.refresh_windows();
                });
            }
        })
        .detach();
    }

    pub fn profile_image(file: &str, diameter: f32, cx: &App) -> Option<Arc<RenderImage>> {
        let store = cx.try_global::<Self>()?;
        match store.profile_images.get(file) {
            Some(images) => images
                .as_ref()
                .map(|images| images.for_diameter(diameter).clone()),
            None => {
                if store.requested.borrow_mut().insert(file.to_string()) {
                    store.requests.try_send(file.to_string()).ok();
                }
                None
            }
        }
    }

    fn profile_file<'a>(email: &str, cx: &'a App) -> Option<&'a str> {
        if !cx.has_global::<SettingsStore>() {
            return None;
        }
        let settings = SettingsStore::get(cx);
        let active = settings.active_profile;
        settings
            .profiles
            .iter()
            .filter(|profile| profile.avatar.is_some() && same_email(&profile.git_email, email))
            .min_by_key(|profile| Some(profile.id) != active)?
            .avatar
            .as_deref()
    }

    pub fn for_author(
        email: &str,
        origin: Option<AuthorOrigin>,
        diameter: f32,
        cx: &App,
    ) -> Option<Arc<RenderImage>> {
        if let Some(file) = Self::profile_file(email, cx) {
            return Self::profile_image(file, diameter, cx);
        }
        if !shows_remote_avatars(cx) {
            return None;
        }
        let store = cx.try_global::<Self>()?;
        let email = normalized_email(email);
        if let Some(images) = store.remote_images.get(&email) {
            return Some(images.for_diameter(diameter).clone());
        }
        if let Some(origin) = origin.filter(|_| email.contains('@')) {
            store.request(email, origin);
        }
        None
    }

    fn request(&self, email: String, origin: AuthorOrigin) {
        let key = (email, origin.forge.cloned());
        let mut attempts = self.attempts.borrow_mut();
        let due = match attempts.get(&key) {
            None => true,
            Some(Attempt::RetryAt(at)) => Instant::now() >= *at,
            Some(Attempt::Pending | Attempt::Settled) => false,
        };
        if !due {
            return;
        }
        attempts.insert(key.clone(), Attempt::Pending);
        let (email, forge) = key;
        self.lookups
            .try_send(Lookup {
                email,
                forge,
                commit: origin.commit.to_string(),
            })
            .ok();
    }

    fn receive(lookup: Lookup, resolved: Resolved, cx: &mut App) {
        let store = cx.global_mut::<Self>();
        let key = (lookup.email, lookup.forge);
        let found = matches!(resolved, Resolved::Found(_));
        let attempt = match resolved {
            Resolved::Found(images) => {
                store.remote_images.insert(key.0.clone(), images);
                Some(Attempt::Settled)
            }
            Resolved::Missing => Some(Attempt::Settled),
            Resolved::Retry(after) => Some(Attempt::RetryAt(Instant::now() + after)),
            Resolved::Skipped => None,
        };
        let attempts = store.attempts.get_mut();
        match attempt {
            Some(attempt) => attempts.insert(key, attempt),
            None => attempts.remove(&key),
        };
        if found {
            cx.refresh_windows();
        }
    }

    fn keep(profile: ProfileId, avatar: ProcessedAvatar, cx: &mut App) -> String {
        let file = stored_name(profile);
        if cx.has_global::<Self>() {
            cx.global_mut::<Self>()
                .profile_images
                .insert(file.clone(), Some(avatar.images));
        }
        let directory = config_directory();
        let path = directory.join(&file);
        let png = avatar.png;
        cx.background_spawn(async move {
            std::fs::create_dir_all(&directory)
                .and_then(|_| std::fs::write(&path, &png))
                .ok();
        })
        .detach();
        file
    }

    pub fn forget(file: String, cx: &mut App) {
        let released = cx
            .has_global::<Self>()
            .then(|| cx.global_mut::<Self>().profile_images.remove(&file))
            .flatten()
            .flatten();
        if let Some(images) = released {
            images.release(cx);
        }
        if let Some(path) = stored_path(&file) {
            cx.background_spawn(async move {
                std::fs::remove_file(path).ok();
            })
            .detach();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{ProfileDraft, Settings};
    use gpui_kit::TestAppContext;
    use image::Rgba;

    const RED: Rgba<u8> = Rgba([255, 0, 0, 255]);
    const GREEN: Rgba<u8> = Rgba([0, 255, 0, 255]);

    fn framed(width: u32, height: u32, border: u32, vertical: bool) -> DynamicImage {
        DynamicImage::ImageRgba8(RgbaImage::from_fn(width, height, |x, y| {
            let position = if vertical { y } else { x };
            let length = if vertical { height } else { width };
            if position < border || position >= length - border {
                RED
            } else {
                GREEN
            }
        }))
    }

    #[test]
    fn crops_wide_and_tall_images_to_their_centred_square() {
        for vertical in [false, true] {
            let (width, height) = if vertical { (4, 10) } else { (10, 4) };
            let cropped = square(&framed(width, height, 3, vertical), 4);
            assert_eq!(cropped.dimensions(), (4, 4));
            assert!(cropped.pixels().all(|pixel| *pixel == GREEN));
        }
    }

    #[test]
    fn scales_the_square_to_the_requested_side() {
        let scaled = square(&framed(300, 200, 50, false), STORED_SIDE);
        assert_eq!(scaled.dimensions(), (STORED_SIDE, STORED_SIDE));
        assert_eq!(*scaled.get_pixel(STORED_SIDE / 2, STORED_SIDE / 2), GREEN);
    }

    #[test]
    fn reads_an_image_file_into_a_small_square_png() {
        let directory = std::env::temp_dir().join(format!("gitkrab-avatar-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let picture = directory.join("picture.jpg");
        framed(400, 300, 50, false)
            .into_rgb8()
            .save_with_format(&picture, ImageFormat::Jpeg)
            .unwrap();
        let text = directory.join("notes.png");
        std::fs::write(&text, "not an image").unwrap();

        let avatar = read_avatar_file(&picture).unwrap();
        let rejected = read_avatar_file(&text);
        std::fs::remove_dir_all(&directory).unwrap();

        let stored = image::load_from_memory_with_format(&avatar.png, ImageFormat::Png).unwrap();
        assert_eq!(
            (stored.width(), stored.height()),
            (STORED_SIDE, STORED_SIDE)
        );
        assert_eq!(rejected.err().as_deref(), Some(UNSUPPORTED_IMAGE));
    }

    #[test]
    fn only_touches_avatar_files_it_wrote_itself() {
        let name = stored_name(3);
        assert!(name.starts_with("avatar-3-") && name.ends_with(".png"));
        assert!(stored_path(&name).is_some());
        for foreign in [
            "settings.json",
            "avatar-../../x.png",
            "avatar-1/x.png",
            "x.png",
        ] {
            assert_eq!(stored_path(foreign), None, "{foreign}");
        }
    }

    fn images(shade: u8) -> AvatarImages {
        AvatarImages::from_square(&RgbaImage::from_pixel(
            8,
            8,
            Rgba([shade, shade, shade, 255]),
        ))
    }

    #[gpui_kit::test]
    fn prefers_the_profile_avatar_then_the_remote_one_and_asks_once(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let mut settings = Settings::default();
            let work = settings.add_profile(&ProfileDraft {
                name: "Work".to_string(),
                git_name: "Ada Lovelace".to_string(),
                git_email: "Ada@Example.com".to_string(),
            });
            settings.set_profile_avatar(work, Some("avatar-1-1.png".to_string()));
            SettingsStore::keep_in_memory(settings, cx);
            let (mut store, _, waiting) = AvatarStore::new();
            let (profile, remote) = (images(10), images(200));
            store
                .profile_images
                .insert("avatar-1-1.png".to_string(), Some(profile.clone()));
            for email in ["ada@example.com", "bob@example.com"] {
                store
                    .remote_images
                    .insert(email.to_string(), remote.clone());
            }
            cx.set_global(store);
            let origin = Some(AuthorOrigin {
                forge: None,
                commit: "0123456789abcdef0123456789abcdef01234567",
            });
            let shown = |email: &str, cx: &App| AvatarStore::for_author(email, origin, 18., cx);
            let is = |shown: Option<Arc<RenderImage>>, expected: &AvatarImages| {
                shown.is_some_and(|image| Arc::ptr_eq(&image, &expected.small))
            };

            assert!(is(shown(" ada@example.com", cx), &profile));
            assert!(is(shown("BOB@example.com", cx), &remote));
            assert!(shown("carol@example.com", cx).is_none());
            assert!(shown("Carol@example.com", cx).is_none());
            assert_eq!(waiting.len(), 1);

            SettingsStore::update_preferences(cx, |preferences| {
                preferences.show_remote_avatars = false;
            });
            assert!(is(shown("ada@example.com", cx), &profile));
            assert!(shown("bob@example.com", cx).is_none());
            assert!(shown("dan@example.com", cx).is_none());
            assert_eq!(waiting.len(), 1);
        });
    }

    #[test]
    fn compares_emails_without_case_or_surrounding_spaces() {
        assert!(same_email(" Ada@Example.com", "ada@example.com "));
        assert!(!same_email("ada@example.com", "bob@example.com"));
    }
}
