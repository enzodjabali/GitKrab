use std::iter;
use std::sync::Arc;

use gpui_kit::{
    App, Bounds, Corners, Hsla, IntoElement, Pixels, RenderImage, RenderOnce, SharedString, Styled,
    Window, canvas, fill, hsla, point, px, size,
};

use crate::avatars::{AuthorOrigin, AvatarStore, Forge};
use crate::settings::Profile;
use crate::theme::Palette;

const GRID_SIZE: usize = 5;
const MIRRORED_COLUMNS: usize = 3;
const PATTERN_RATIO: f32 = 0.7;
const HUE_STEPS: u64 = 360;

pub fn seed_hash(seed: &str) -> u64 {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    seed.trim()
        .to_lowercase()
        .bytes()
        .fold(OFFSET, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(PRIME)
        })
}

pub fn seed_color(seed: &str) -> Hsla {
    hash_color(seed_hash(seed))
}

fn hash_color(hash: u64) -> Hsla {
    let hue = (hash >> 20) % HUE_STEPS;
    hsla(hue as f32 / HUE_STEPS as f32, 0.55, 0.62, 1.)
}

fn identicon_cells(hash: u64) -> impl Iterator<Item = (usize, usize)> {
    (0..GRID_SIZE).flat_map(move |row| {
        (0..MIRRORED_COLUMNS)
            .filter(move |column| (hash >> (row * MIRRORED_COLUMNS + column)) & 1 == 1)
            .flat_map(|column| {
                let mirrored = GRID_SIZE - 1 - column;
                iter::once(column).chain((mirrored != column).then_some(mirrored))
            })
            .map(move |column| (row, column))
    })
}

pub fn paint_identicon(bounds: Bounds<Pixels>, seed: &str, background: Hsla, window: &mut Window) {
    let hash = seed_hash(seed);
    let color = hash_color(hash);
    let diameter = bounds.size.width.min(bounds.size.height);
    window.paint_quad(fill(bounds, background).corner_radii(diameter / 2.));

    let cell = px((f32::from(diameter) * PATTERN_RATIO / GRID_SIZE as f32)
        .floor()
        .max(1.));
    let pattern = cell * GRID_SIZE as f32;
    let origin = point(
        bounds.origin.x + (bounds.size.width - pattern) / 2.,
        bounds.origin.y + (bounds.size.height - pattern) / 2.,
    );
    for (row, column) in identicon_cells(hash) {
        let cell_origin = point(
            origin.x + cell * column as f32,
            origin.y + cell * row as f32,
        );
        window.paint_quad(fill(Bounds::new(cell_origin, size(cell, cell)), color));
    }
}

pub fn paint_avatar(
    bounds: Bounds<Pixels>,
    image: Option<&Arc<RenderImage>>,
    seed: &str,
    background: Hsla,
    window: &mut Window,
) {
    let Some(image) = image else {
        paint_identicon(bounds, seed, background, window);
        return;
    };
    let radius = bounds.size.width.min(bounds.size.height) / 2.;
    window.paint_quad(fill(bounds, background).corner_radii(radius));
    window
        .paint_image(
            bounds,
            bounds,
            Corners::all(radius),
            image.clone(),
            0,
            false,
        )
        .ok();
}

enum Picture {
    Author(Option<(Option<Forge>, String)>),
    Profile(Option<String>),
    Image(Option<Arc<RenderImage>>),
}

#[derive(IntoElement)]
pub struct Avatar {
    seed: SharedString,
    diameter: Pixels,
    picture: Picture,
}

impl Avatar {
    pub fn new(seed: impl Into<SharedString>) -> Self {
        Self {
            seed: seed.into(),
            diameter: px(28.),
            picture: Picture::Author(None),
        }
    }

    pub fn profile(profile: &Profile) -> Self {
        Self::new(profile.git_email.clone()).profile_file(profile.avatar.clone())
    }

    pub fn commit(mut self, forge: Option<Forge>, commit: impl Into<String>) -> Self {
        self.picture = Picture::Author(Some((forge, commit.into())));
        self
    }

    pub fn profile_file(mut self, file: Option<String>) -> Self {
        self.picture = Picture::Profile(file);
        self
    }

    pub fn image(mut self, image: Option<Arc<RenderImage>>) -> Self {
        self.picture = Picture::Image(image);
        self
    }

    pub fn diameter(mut self, diameter: Pixels) -> Self {
        self.diameter = diameter;
        self
    }
}

impl RenderOnce for Avatar {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let background = Palette::of(cx).avatar;
        let diameter = f32::from(self.diameter);
        let image = match self.picture {
            Picture::Author(origin) => {
                let origin = origin.as_ref().map(|(forge, commit)| AuthorOrigin {
                    forge: forge.as_ref(),
                    commit,
                });
                AvatarStore::for_author(&self.seed, origin, diameter, cx)
            }
            Picture::Profile(file) => {
                file.and_then(|file| AvatarStore::profile_image(&file, diameter, cx))
            }
            Picture::Image(image) => image,
        };
        let seed = self.seed;
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                paint_avatar(bounds, image.as_ref(), &seed, background, window)
            },
        )
        .size(self.diameter)
        .flex_shrink_0()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn identicons_paint_each_cell_once_in_a_mirrored_pattern() {
        for seed in ["ada@example.com", "bob@example.com", "", "Ada Lovelace"] {
            let hash = seed_hash(seed);
            let cells: Vec<(usize, usize)> = identicon_cells(hash).collect();
            let unique: HashSet<(usize, usize)> = cells.iter().copied().collect();

            assert_eq!(unique.len(), cells.len());
            for &(row, column) in &cells {
                assert!(row < GRID_SIZE && column < GRID_SIZE);
                assert!(unique.contains(&(row, GRID_SIZE - 1 - column)));
            }
            for row in 0..GRID_SIZE {
                for column in 0..MIRRORED_COLUMNS {
                    let set = (hash >> (row * MIRRORED_COLUMNS + column)) & 1 == 1;
                    assert_eq!(unique.contains(&(row, column)), set);
                }
            }
        }
        assert_eq!(identicon_cells(u64::MAX).count(), GRID_SIZE * GRID_SIZE);
    }

    #[test]
    fn hashes_ignore_case_and_surrounding_spaces() {
        assert_eq!(seed_hash("Ada@Example.com "), seed_hash("ada@example.com"));
        assert_ne!(seed_hash("ada@example.com"), seed_hash("bob@example.com"));
    }
}
