use gpui_kit::{
    App, Bounds, Hsla, IntoElement, Pixels, RenderOnce, SharedString, Styled, Window, canvas, fill,
    hsla, point, px, size,
};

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
    let hue = (seed_hash(seed) >> 20) % HUE_STEPS;
    hsla(hue as f32 / HUE_STEPS as f32, 0.55, 0.62, 1.)
}

pub fn paint_identicon(bounds: Bounds<Pixels>, seed: &str, background: Hsla, window: &mut Window) {
    let hash = seed_hash(seed);
    let color = seed_color(seed);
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
    for row in 0..GRID_SIZE {
        for column in 0..MIRRORED_COLUMNS {
            let bit = row * MIRRORED_COLUMNS + column;
            if (hash >> bit) & 1 == 0 {
                continue;
            }
            for target in [column, GRID_SIZE - 1 - column] {
                let cell_origin = point(
                    origin.x + cell * target as f32,
                    origin.y + cell * row as f32,
                );
                window.paint_quad(fill(Bounds::new(cell_origin, size(cell, cell)), color));
            }
        }
    }
}

#[derive(IntoElement)]
pub struct Avatar {
    seed: SharedString,
    diameter: Pixels,
}

impl Avatar {
    pub fn new(seed: impl Into<SharedString>) -> Self {
        Self {
            seed: seed.into(),
            diameter: px(28.),
        }
    }

    pub fn diameter(mut self, diameter: Pixels) -> Self {
        self.diameter = diameter;
        self
    }
}

impl RenderOnce for Avatar {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let background = Palette::of(cx).avatar;
        let seed = self.seed;
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| paint_identicon(bounds, &seed, background, window),
        )
        .size(self.diameter)
        .flex_shrink_0()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_ignore_case_and_surrounding_spaces() {
        assert_eq!(seed_hash("Ada@Example.com "), seed_hash("ada@example.com"));
        assert_ne!(seed_hash("ada@example.com"), seed_hash("bob@example.com"));
    }
}
