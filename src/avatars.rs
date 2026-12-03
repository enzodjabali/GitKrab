mod cache;
mod recently_used;
mod remote;

use std::cell::{OnceCell, RefCell};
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
use recently_used::RecentlyUsed;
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
const WORKERS: usize = 2;
const REMOTE_IMAGE_BYTES: usize = 8 * 1024 * 1024;
const REFRESH_INTERVAL: Duration = Duration::from_millis(100);
pub const ACCEPTED_FORMATS: [ImageFormat; 5] = [
    ImageFormat::Png,
    ImageFormat::Jpeg,
    ImageFormat::Gif,
    ImageFormat::WebP,
    ImageFormat::Bmp,
];
const UNSUPPORTED_IMAGE: &str = "Choose a PNG, JPEG, GIF, WebP or BMP image";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum AvatarSize {
    Small,
    Large,
}

impl AvatarSize {
    fn for_diameter(diameter: f32) -> Self {
        if diameter <= SMALL_DIAMETER_LIMIT {
            Self::Small
        } else {
            Self::Large
        }
    }

    fn other(self) -> Self {
        match self {
            Self::Small => Self::Large,
            Self::Large => Self::Small,
        }
    }

    fn scale(self, square: &RgbaImage) -> Arc<RenderImage> {
        let side = match self {
            Self::Small => SMALL_SIDE,
            Self::Large => LARGE_SIDE,
        };
        render_image(image::imageops::resize(
            square,
            side,
            side,
            FilterType::Lanczos3,
        ))
    }
}

#[derive(Clone)]
pub struct AvatarImages {
    small: Arc<RenderImage>,
    large: Arc<RenderImage>,
}

impl AvatarImages {
    pub fn from_square(image: &RgbaImage) -> Self {
        Self {
            small: AvatarSize::Small.scale(image),
            large: AvatarSize::Large.scale(image),
        }
    }

    pub fn for_diameter(&self, diameter: f32) -> &Arc<RenderImage> {
        match AvatarSize::for_diameter(diameter) {
            AvatarSize::Small => &self.small,
            AvatarSize::Large => &self.large,
        }
    }

    fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.small, &other.small)
    }

    fn release(self, cx: &mut App) {
        release_images(vec![self.small, self.large], cx);
    }
}

fn release_images(images: Vec<Arc<RenderImage>>, cx: &mut App) {
    if images.is_empty() {
        return;
    }
    cx.defer(move |cx| {
        for image in images {
            cx.drop_image(image, None);
        }
    });
}

fn pixel_bytes(image: &RenderImage) -> usize {
    (0..image.frame_count())
        .filter_map(|frame| image.as_bytes(frame))
        .map(<[u8]>::len)
        .sum()
}

#[derive(Clone)]
pub struct ProcessedAvatar {
    png: Arc<[u8]>,
    pub images: AvatarImages,
}

impl ProcessedAvatar {
    pub fn discard(self, cx: &mut App) {
        if !AvatarStore::keeps(&self.images, cx) {
            self.images.release(cx);
        }
    }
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
    let square = square_from_png(&std::fs::read(path).ok()?)?;
    Some(AvatarImages::from_square(&square))
}

fn square_from_png(png: &[u8]) -> Option<RgbaImage> {
    let decoded = decode(png, &[ImageFormat::Png]).ok()?;
    Some(square(&decoded, STORED_SIDE))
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
    size: AvatarSize,
}

enum Resolved {
    Found(Arc<RenderImage>),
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
            if let Some(square) = square_from_png(&png) {
                return Resolved::Found(lookup.size.scale(&square));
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
            Resolved::Found(lookup.size.scale(&square))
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

fn receive_in_batches<T: 'static>(
    arrivals: async_channel::Receiver<T>,
    cx: &mut App,
    mut deliver: impl FnMut(Vec<T>, &mut App) -> bool + 'static,
) {
    cx.spawn(async move |cx| {
        while let Ok(first) = arrivals.recv().await {
            let batch = std::iter::once(first)
                .chain(std::iter::from_fn(|| arrivals.try_recv().ok()))
                .collect();
            let changed = cx.update(|cx| {
                let changed = deliver(batch, cx);
                if changed {
                    cx.refresh_windows();
                }
                changed
            });
            if changed {
                cx.background_executor().timer(REFRESH_INTERVAL).await;
            }
        }
    })
    .detach();
}

pub struct AvatarStore {
    profile_images: HashMap<String, Option<AvatarImages>>,
    requested: RefCell<HashSet<String>>,
    loaded: async_channel::Sender<(String, Option<AvatarImages>)>,
    remote_images: RecentlyUsed<(String, AvatarSize), Arc<RenderImage>>,
    attempts: RefCell<HashMap<AttemptKey, Attempt>>,
    resolver: OnceCell<Arc<Resolver<HttpFetch>>>,
    lookups: OnceCell<async_channel::Sender<Lookup>>,
    answers: async_channel::Sender<(Lookup, Resolved)>,
    enabled: Arc<AtomicBool>,
}

impl Global for AvatarStore {}

impl AvatarStore {
    fn new(
        loaded: async_channel::Sender<(String, Option<AvatarImages>)>,
        answers: async_channel::Sender<(Lookup, Resolved)>,
        enabled: Arc<AtomicBool>,
    ) -> Self {
        Self {
            profile_images: HashMap::new(),
            requested: RefCell::default(),
            loaded,
            remote_images: RecentlyUsed::new(REMOTE_IMAGE_BYTES),
            attempts: RefCell::default(),
            resolver: OnceCell::new(),
            lookups: OnceCell::new(),
            answers,
            enabled,
        }
    }

    pub fn init(cx: &mut App) {
        let (loaded, loaded_images) = async_channel::unbounded();
        let (answers, answered) = async_channel::unbounded();
        let enabled = Arc::new(AtomicBool::new(shows_remote_avatars(cx)));
        cx.set_global(Self::new(loaded, answers, enabled));
        cx.background_spawn(async move {
            DiskCache::new(config_directory().join(CACHE_DIRECTORY)).prune(SystemTime::now())
        })
        .detach();
        cx.observe_global::<SettingsStore>(Self::follow_preferences)
            .detach();
        receive_in_batches(loaded_images, cx, |loaded, cx| {
            cx.global_mut::<Self>().profile_images.extend(loaded);
            true
        });
        receive_in_batches(answered, cx, |answers, cx| {
            let mut found = false;
            for (lookup, resolved) in answers {
                found |= Self::receive(lookup, resolved, cx);
            }
            found
        });
    }

    fn start_workers(&self) -> async_channel::Sender<Lookup> {
        let (lookups, waiting) = async_channel::unbounded();
        let resolver = self.resolver.get_or_init(|| {
            Arc::new(Resolver::new(HttpFetch::new(
                format!("{APP_NAME}/{VERSION}"),
                self.enabled.clone(),
            )))
        });
        let cache = DiskCache::new(config_directory().join(CACHE_DIRECTORY));
        for _ in 0..WORKERS {
            let (waiting, answers, resolver, cache, enabled) = (
                waiting.clone(),
                self.answers.clone(),
                resolver.clone(),
                cache.clone(),
                self.enabled.clone(),
            );
            std::thread::Builder::new()
                .name("avatars".to_string())
                .spawn(move || serve(waiting, answers, resolver, cache, enabled))
                .ok();
        }
        lookups
    }

    fn follow_preferences(cx: &mut App) {
        let shown = shows_remote_avatars(cx);
        let was_shown = cx.global::<Self>().enabled.swap(shown, Ordering::Relaxed);
        if was_shown && !shown {
            Self::forget_remote_avatars(cx);
        }
    }

    fn forget_remote_avatars(cx: &mut App) {
        let store = cx.global_mut::<Self>();
        store.lookups.take();
        store
            .attempts
            .get_mut()
            .retain(|_, attempt| !matches!(attempt, Attempt::Pending));
        let forgotten = store.remote_images.drain().collect();
        release_images(forgotten, cx);
    }

    pub fn profile_image(file: &str, diameter: f32, cx: &App) -> Option<Arc<RenderImage>> {
        let store = cx.try_global::<Self>()?;
        match store.profile_images.get(file) {
            Some(images) => images
                .as_ref()
                .map(|images| images.for_diameter(diameter).clone()),
            None => {
                if store.requested.borrow_mut().insert(file.to_string()) {
                    let (file, loaded) = (file.to_string(), store.loaded.clone());
                    cx.background_spawn(async move {
                        let images = stored_path(&file).as_deref().and_then(load_stored);
                        loaded.send((file, images)).await.ok();
                    })
                    .detach();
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
        let wanted = (normalized_email(email), AvatarSize::for_diameter(diameter));
        if let Some(image) = store.remote_images.get(&wanted) {
            return Some(image.clone());
        }
        if let Some(origin) = origin.filter(|_| wanted.0.contains('@')) {
            store.request(&wanted, origin);
        }
        let (email, size) = wanted;
        store.remote_images.get(&(email, size.other())).cloned()
    }

    fn request(&self, (email, size): &(String, AvatarSize), origin: AuthorOrigin) {
        let key = (email.clone(), origin.forge.cloned());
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
            .get_or_init(|| self.start_workers())
            .try_send(Lookup {
                email,
                forge,
                commit: origin.commit.to_string(),
                size: *size,
            })
            .ok();
    }

    fn receive(lookup: Lookup, resolved: Resolved, cx: &mut App) -> bool {
        if !shows_remote_avatars(cx) {
            return false;
        }
        let store = cx.global_mut::<Self>();
        let key = (lookup.email, lookup.forge);
        let attempts = store.attempts.get_mut();
        match resolved {
            Resolved::Found(image) => {
                attempts.remove(&key);
                let weight = pixel_bytes(&image);
                let forgotten = store
                    .remote_images
                    .insert((key.0, lookup.size), image, weight);
                release_images(forgotten, cx);
                true
            }
            Resolved::Missing => {
                attempts.insert(key, Attempt::Settled);
                false
            }
            Resolved::Retry(after) => {
                attempts.insert(key, Attempt::RetryAt(Instant::now() + after));
                false
            }
            Resolved::Skipped => {
                attempts.remove(&key);
                false
            }
        }
    }

    fn keeps(images: &AvatarImages, cx: &App) -> bool {
        cx.try_global::<Self>().is_some_and(|store| {
            store
                .profile_images
                .values()
                .flatten()
                .any(|kept| kept.same(images))
        })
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
    use std::rc::Rc;

    use super::*;
    use crate::settings::{ProfileDraft, Settings};
    use crate::ui::avatar::Avatar;
    use crate::{theme, ui};
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{
        AnyWindowHandle, Context, IntoElement, ParentElement, Render, TestAppContext, Window,
        WindowOptions, div, px,
    };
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

    const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

    fn images(shade: u8) -> AvatarImages {
        AvatarImages::from_square(&RgbaImage::from_pixel(
            8,
            8,
            Rgba([shade, shade, shade, 255]),
        ))
    }

    fn test_store() -> (AvatarStore, async_channel::Receiver<Lookup>) {
        let (loaded, _) = async_channel::unbounded();
        let (answers, _) = async_channel::unbounded();
        let store = AvatarStore::new(loaded, answers, Arc::new(AtomicBool::new(true)));
        let (lookups, waiting) = async_channel::unbounded();
        store.lookups.set(lookups).ok();
        (store, waiting)
    }

    fn origin() -> Option<AuthorOrigin<'static>> {
        Some(AuthorOrigin {
            forge: None,
            commit: COMMIT,
        })
    }

    fn shows(shown: Option<Arc<RenderImage>>, expected: &Arc<RenderImage>) -> bool {
        shown.is_some_and(|image| Arc::ptr_eq(&image, expected))
    }

    fn answer(email: &str, size: AvatarSize, resolved: Resolved, cx: &mut App) -> bool {
        let lookup = Lookup {
            email: email.to_string(),
            forge: None,
            commit: COMMIT.to_string(),
            size,
        };
        AvatarStore::receive(lookup, resolved, cx)
    }

    fn found(email: &str, size: AvatarSize, image: &Arc<RenderImage>, cx: &mut App) -> bool {
        answer(email, size, Resolved::Found(image.clone()), cx)
    }

    fn set_remote_avatars_shown(shown: bool, cx: &mut App) {
        SettingsStore::update_preferences(cx, |preferences| {
            preferences.show_remote_avatars = shown;
        });
        AvatarStore::follow_preferences(cx);
    }

    fn lookups_per_author(waiting: &async_channel::Receiver<Lookup>) -> HashMap<String, usize> {
        let mut asked = HashMap::new();
        while let Ok(lookup) = waiting.try_recv() {
            *asked.entry(lookup.email).or_default() += 1;
        }
        asked
    }

    struct Painted(Box<dyn Fn() -> Vec<Avatar>>);

    impl Render for Painted {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().children((self.0)())
        }
    }

    fn paint(
        avatars: impl Fn() -> Vec<Avatar> + 'static,
        cx: &mut TestAppContext,
    ) -> AnyWindowHandle {
        let handle = cx.update(|cx| {
            ui::init(cx);
            theme::init(cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| {
                cx.new(|_| Painted(Box::new(avatars)))
            })
            .unwrap()
            .0
        });
        render_frame(handle, cx);
        handle
    }

    fn render_frame(handle: AnyWindowHandle, cx: &mut TestAppContext) {
        cx.update_window(handle, |_, window, cx| window.render_frame(cx))
            .unwrap();
    }

    fn in_atlas(handle: AnyWindowHandle, image: &RenderImage, cx: &mut TestAppContext) -> bool {
        cx.update_window(handle, |_, window, _| window.has_image_atlas_entry(image))
            .unwrap()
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
            let (mut store, waiting) = test_store();
            let (profile, remote) = (images(10), images(200).small);
            store
                .profile_images
                .insert("avatar-1-1.png".to_string(), Some(profile.clone()));
            for email in ["ada@example.com", "bob@example.com"] {
                let key = (email.to_string(), AvatarSize::Small);
                store
                    .remote_images
                    .insert(key, remote.clone(), pixel_bytes(&remote));
            }
            cx.set_global(store);
            let shown = |email: &str, cx: &App| AvatarStore::for_author(email, origin(), 18., cx);

            assert!(shows(shown(" ada@example.com", cx), &profile.small));
            assert!(shows(shown("BOB@example.com", cx), &remote));
            assert!(shown("carol@example.com", cx).is_none());
            assert!(shown("Carol@example.com", cx).is_none());
            assert_eq!(waiting.len(), 1);

            SettingsStore::update_preferences(cx, |preferences| {
                preferences.show_remote_avatars = false;
            });
            assert!(shows(shown("ada@example.com", cx), &profile.small));
            assert!(shown("bob@example.com", cx).is_none());
            assert!(shown("dan@example.com", cx).is_none());
            assert_eq!(waiting.len(), 1);
        });
    }

    #[gpui_kit::test]
    fn shows_the_size_it_has_while_the_other_one_loads(cx: &mut TestAppContext) {
        cx.update(|cx| {
            SettingsStore::keep_in_memory(Settings::default(), cx);
            let (mut store, waiting) = test_store();
            let small = images(50).small;
            store.remote_images.insert(
                ("bob@example.com".to_string(), AvatarSize::Small),
                small.clone(),
                pixel_bytes(&small),
            );
            cx.set_global(store);
            let large = |cx: &App| AvatarStore::for_author("bob@example.com", origin(), 36., cx);

            assert!(shows(large(cx), &small));
            assert!(shows(large(cx), &small));
            let lookup = waiting.try_recv().unwrap();
            assert_eq!(
                (lookup.email.as_str(), lookup.size),
                ("bob@example.com", AvatarSize::Large)
            );
            assert!(waiting.is_empty());

            let loaded = images(60).large;
            assert!(found("bob@example.com", AvatarSize::Large, &loaded, cx));
            assert!(shows(large(cx), &loaded));
            assert!(shows(
                AvatarStore::for_author("bob@example.com", origin(), 18., cx),
                &small
            ));
            assert!(waiting.is_empty());
        });
    }

    #[gpui_kit::test]
    fn delivers_arrivals_in_batches_at_most_once_per_interval(cx: &mut TestAppContext) {
        let (arrive, arrivals) = async_channel::unbounded();
        let batches = Rc::new(RefCell::new(Vec::new()));
        let delivered = batches.clone();
        cx.update(|cx| {
            receive_in_batches(arrivals, cx, move |batch: Vec<u32>, _| {
                let changed = !batch.contains(&0);
                delivered.borrow_mut().push(batch);
                changed
            });
        });
        let send = |values: &[u32]| {
            for value in values {
                arrive.try_send(*value).unwrap();
            }
        };

        send(&[1, 2, 3]);
        cx.run_until_parked();
        send(&[4, 5]);
        cx.run_until_parked();
        assert_eq!(*batches.borrow(), [vec![1, 2, 3]]);

        cx.executor().advance_clock(REFRESH_INTERVAL);
        cx.run_until_parked();
        assert_eq!(*batches.borrow(), [vec![1, 2, 3], vec![4, 5]]);

        cx.executor().advance_clock(REFRESH_INTERVAL);
        send(&[0]);
        cx.run_until_parked();
        send(&[6]);
        cx.run_until_parked();
        assert_eq!(
            *batches.borrow(),
            [vec![1, 2, 3], vec![4, 5], vec![0], vec![6]]
        );
    }

    #[gpui_kit::test]
    fn forgets_the_least_recently_shown_avatars_and_releases_their_images(cx: &mut TestAppContext) {
        let (store, waiting) = test_store();
        let (oldest, filler, newest) = (images(1).small, images(2).small, images(3).small);
        cx.update(|cx| {
            SettingsStore::keep_in_memory(Settings::default(), cx);
            cx.set_global(store);
            found("oldest@example.com", AvatarSize::Small, &oldest, cx);
        });
        let handle = paint(
            || {
                ["oldest@example.com", "newest@example.com"]
                    .map(|email| Avatar::new(email).diameter(px(18.)))
                    .into()
            },
            cx,
        );
        assert!(in_atlas(handle, &oldest, cx));

        cx.update(|cx| {
            let remembered = REMOTE_IMAGE_BYTES / pixel_bytes(&filler);
            for author in 1..remembered {
                let email = format!("author-{author}@example.com");
                found(&email, AvatarSize::Small, &filler, cx);
            }
            found("newest@example.com", AvatarSize::Small, &newest, cx);
        });
        render_frame(handle, cx);
        assert!(!in_atlas(handle, &oldest, cx));
        assert!(in_atlas(handle, &newest, cx));
        cx.update(|cx| {
            let shown = AvatarStore::for_author("oldest@example.com", origin(), 18., cx);
            assert!(shown.is_none());
            assert_eq!(waiting.len(), 1);
        });

        cx.update(|cx| {
            set_remote_avatars_shown(false, cx);
            assert!(cx.global::<AvatarStore>().lookups.get().is_none());
        });
        render_frame(handle, cx);
        assert!(!in_atlas(handle, &newest, cx));
        cx.update(|cx| set_remote_avatars_shown(true, cx));
        render_frame(handle, cx);
        assert!(!in_atlas(handle, &newest, cx));
        cx.update(|cx| assert!(cx.global::<AvatarStore>().lookups.get().is_none()));
    }

    #[gpui_kit::test]
    fn waits_for_the_retry_time_of_failed_lookups_however_many_authors_it_meets(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            SettingsStore::keep_in_memory(Settings::default(), cx);
            let (store, waiting) = test_store();
            cx.set_global(store);
            let shown = |email: &str, cx: &App| AvatarStore::for_author(email, origin(), 18., cx);
            let retry = Duration::from_secs(600);

            shown("failed@example.com", cx);
            answer(
                "failed@example.com",
                AvatarSize::Small,
                Resolved::Retry(retry),
                cx,
            );
            shown("waiting@example.com", cx);
            for author in 0..2000 {
                let email = format!("author-{author}@example.com");
                shown(&email, cx);
                answer(&email, AvatarSize::Small, Resolved::Retry(retry), cx);
            }
            shown("failed@example.com", cx);
            shown("waiting@example.com", cx);
            let asked = lookups_per_author(&waiting);
            assert_eq!(asked.len(), 2002);
            assert!(asked.values().all(|lookups| *lookups == 1));

            set_remote_avatars_shown(false, cx);
            set_remote_avatars_shown(true, cx);
            shown("failed@example.com", cx);
            shown("author-0@example.com", cx);
            assert!(cx.global::<AvatarStore>().lookups.get().is_none());
        });
    }

    #[gpui_kit::test]
    fn keeps_its_resolver_when_remote_avatars_are_turned_off_and_on(cx: &mut TestAppContext) {
        cx.update(|cx| {
            SettingsStore::keep_in_memory(Settings::default(), cx);
            let (loaded, _) = async_channel::unbounded();
            let (answers, _) = async_channel::unbounded();
            let enabled = Arc::new(AtomicBool::new(true));
            cx.set_global(AvatarStore::new(loaded, answers, enabled));
            let resolver = |cx: &App| cx.global::<AvatarStore>().resolver.get().cloned();
            let start = |cx: &App| {
                let store = cx.global::<AvatarStore>();
                store.lookups.get_or_init(|| store.start_workers());
            };
            assert!(resolver(cx).is_none());

            start(cx);
            let first = resolver(cx).unwrap();
            set_remote_avatars_shown(false, cx);
            assert!(cx.global::<AvatarStore>().lookups.get().is_none());
            set_remote_avatars_shown(true, cx);
            start(cx);
            assert!(Arc::ptr_eq(&resolver(cx).unwrap(), &first));
            set_remote_avatars_shown(false, cx);
        });
    }

    fn release_inside_the_window(
        handle: AnyWindowHandle,
        release: impl FnOnce(&mut App),
        cx: &mut TestAppContext,
    ) {
        cx.update_window(handle, |_, _, cx| release(cx)).unwrap();
    }

    #[gpui_kit::test]
    fn releases_profile_images_from_inside_a_window_unless_a_profile_still_shows_them(
        cx: &mut TestAppContext,
    ) {
        let (store, _) = test_store();
        let preview = ProcessedAvatar {
            png: Arc::from(Vec::new()),
            images: images(30),
        };
        let saved = images(40);
        cx.update(|cx| {
            SettingsStore::keep_in_memory(Settings::default(), cx);
            cx.set_global(store);
        });
        let shown = [preview.images.large.clone(), saved.large.clone()];
        let handle = paint(
            move || {
                shown
                    .iter()
                    .map(|image| Avatar::new("profile").image(Some(image.clone())))
                    .collect()
            },
            cx,
        );
        cx.update(|cx| {
            let store = cx.global_mut::<AvatarStore>();
            store
                .profile_images
                .insert("kept.png".to_string(), Some(preview.images.clone()));
            store
                .profile_images
                .insert("saved.png".to_string(), Some(saved.clone()));
        });

        let discarded = preview.clone();
        release_inside_the_window(handle, |cx| discarded.discard(cx), cx);
        assert!(in_atlas(handle, &preview.images.large, cx));

        release_inside_the_window(
            handle,
            |cx| {
                cx.global_mut::<AvatarStore>()
                    .profile_images
                    .remove("kept.png");
            },
            cx,
        );
        let discarded = preview.clone();
        release_inside_the_window(handle, |cx| discarded.discard(cx), cx);
        assert!(!in_atlas(handle, &preview.images.large, cx));

        assert!(in_atlas(handle, &saved.large, cx));
        release_inside_the_window(
            handle,
            |cx| AvatarStore::forget("saved.png".to_string(), cx),
            cx,
        );
        assert!(!in_atlas(handle, &saved.large, cx));
    }

    #[test]
    fn compares_emails_without_case_or_surrounding_spaces() {
        assert!(same_email(" Ada@Example.com", "ada@example.com "));
        assert!(!same_email("ada@example.com", "bob@example.com"));
    }
}
