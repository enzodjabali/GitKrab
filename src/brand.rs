use std::borrow::Cow;
use std::sync::Arc;

use gpui_kit::assets::AllAssets;
use gpui_kit::{AssetSource, Img, Pixels, Result, SharedString, Styled, Window, img};

pub const APP_NAME: &str = "GitKrab";
pub const APP_ID: &str = "gitkrab";
pub const PUBLISHER: &str = "edj-labs";

struct Logo {
    pixels: f32,
    path: &'static str,
    png: &'static [u8],
}

const LOGOS: [Logo; 3] = [
    Logo {
        pixels: 64.,
        path: "brand/gitkrab-64.png",
        png: include_bytes!("../assets/brand/gitkrab-64.png"),
    },
    Logo {
        pixels: 128.,
        path: "brand/gitkrab-128.png",
        png: include_bytes!("../assets/brand/gitkrab-128.png"),
    },
    Logo {
        pixels: 256.,
        path: "brand/gitkrab-256.png",
        png: include_bytes!("../assets/brand/gitkrab-256.png"),
    },
];
const WINDOW_ICON: &Logo = &LOGOS[1];

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match LOGOS.iter().find(|logo| logo.path == path) {
            Some(logo) => Ok(Some(Cow::Borrowed(logo.png))),
            None => AllAssets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = AllAssets.list(path)?;
        paths.extend(
            LOGOS
                .iter()
                .filter(|logo| logo.path.starts_with(path))
                .map(|logo| SharedString::from(logo.path)),
        );
        Ok(paths)
    }
}

fn logo_covering(pixels: f32) -> &'static str {
    LOGOS
        .iter()
        .find(|logo| logo.pixels >= pixels)
        .unwrap_or(&LOGOS[LOGOS.len() - 1])
        .path
}

pub fn logo(size: Pixels, window: &Window) -> Img {
    img(logo_covering(f32::from(size) * window.scale_factor()))
        .size(size)
        .flex_shrink_0()
}

pub fn window_icon() -> Option<Arc<image::RgbaImage>> {
    image::load_from_memory_with_format(WINDOW_ICON.png, image::ImageFormat::Png)
        .ok()
        .map(|icon| Arc::new(icon.into_rgba8()))
}

#[cfg(test)]
mod tests {
    use gpui_kit::assets::IconName;

    use super::*;

    const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

    #[test]
    fn serves_the_logo_next_to_the_toolkit_icons() {
        for logo in &LOGOS {
            let png = Assets.load(logo.path).unwrap().unwrap();
            assert!(png.starts_with(PNG_SIGNATURE), "{}", logo.path);
        }
        assert!(Assets.load(&IconName::Search.path()).unwrap().is_some());
        let listed = Assets.list("brand/").unwrap();
        assert_eq!(listed.len(), LOGOS.len());
        assert!(listed.iter().any(|path| path == "brand/gitkrab-256.png"));
    }

    #[test]
    fn picks_the_smallest_logo_that_stays_sharp() {
        assert_eq!(logo_covering(48.), "brand/gitkrab-64.png");
        assert_eq!(logo_covering(64.), "brand/gitkrab-64.png");
        assert_eq!(logo_covering(96.), "brand/gitkrab-128.png");
        assert_eq!(logo_covering(192.), "brand/gitkrab-256.png");
        assert_eq!(logo_covering(600.), "brand/gitkrab-256.png");
    }

    #[test]
    fn every_logo_has_the_size_it_claims() {
        for logo in &LOGOS {
            let decoded = image::load_from_memory(logo.png).unwrap();
            assert_eq!(decoded.width() as f32, logo.pixels, "{}", logo.path);
            assert_eq!(decoded.height() as f32, logo.pixels, "{}", logo.path);
        }
        let icon = window_icon().unwrap();
        assert_eq!((icon.width(), icon.height()), (128, 128));
    }
}
