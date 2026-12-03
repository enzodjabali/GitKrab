use std::time::Duration;

use gpui_kit::{
    App, Bounds, DisplayId, Pixels, PlatformDisplay, Point, Size, Window, WindowBounds, point, px,
    size,
};

use crate::settings::{SettingsStore, WindowPlacement};

pub const SAVE_DELAY: Duration = Duration::from_millis(500);
pub const MINIMUM_SIZE: Size<Pixels> = size(px(960.), px(600.));
const DEFAULT_SIZE: Size<Pixels> = size(px(1440.), px(900.));

struct Screen {
    id: DisplayId,
    uuid: Option<String>,
    area: Bounds<Pixels>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct WindowState {
    maximized: bool,
    fullscreen: bool,
}

pub fn initial_bounds(cx: &App, remembers_position: bool) -> (Option<DisplayId>, WindowBounds) {
    let Some(saved) = &SettingsStore::get(cx).window else {
        let bounds = Bounds::centered(None, DEFAULT_SIZE, cx);
        return (None, WindowBounds::Windowed(bounds));
    };
    let saved = kept_position(saved.clone(), remembers_position);
    let screens: Vec<Screen> = cx
        .displays()
        .iter()
        .map(|display| Screen {
            id: display.id(),
            uuid: display_uuid(display.as_ref()),
            area: display.visible_bounds(),
        })
        .collect();
    let primary = cx.primary_display().map(|display| display.id());
    let (display, bounds) = place(&saved, &screens, primary);
    (display, in_saved_state(&saved, bounds))
}

pub fn enter_state(window: &Window, bounds: WindowBounds) {
    match bounds {
        WindowBounds::Fullscreen(_) if !window.is_fullscreen() => window.toggle_fullscreen(),
        WindowBounds::Maximized(_) if !window.is_maximized() => window.zoom_window(),
        _ => {}
    }
}

pub fn observed(
    previous: Option<&WindowPlacement>,
    window: &Window,
    cx: &App,
    remembers_position: bool,
) -> WindowPlacement {
    let display = window
        .display(cx)
        .and_then(|display| display_uuid(display.as_ref()));
    let state = WindowState {
        maximized: window.is_maximized(),
        fullscreen: window.is_fullscreen(),
    };
    let placement = placement_of(previous, window.window_bounds(), state, display);
    kept_position(placement, remembers_position)
}

fn display_uuid(display: &dyn PlatformDisplay) -> Option<String> {
    display
        .uuid()
        .ok()
        .filter(|uuid| !uuid.is_nil())
        .map(|uuid| uuid.to_string())
}

fn kept_position(placement: WindowPlacement, remembers_position: bool) -> WindowPlacement {
    if remembers_position {
        placement
    } else {
        WindowPlacement {
            x: None,
            y: None,
            ..placement
        }
    }
}

fn placement_of(
    previous: Option<&WindowPlacement>,
    current: WindowBounds,
    reported: WindowState,
    display: Option<String>,
) -> WindowPlacement {
    let maximized = reported.maximized || matches!(current, WindowBounds::Maximized(_));
    let fullscreen = reported.fullscreen || matches!(current, WindowBounds::Fullscreen(_));
    let windowed = match (current, previous) {
        (WindowBounds::Windowed(bounds), _) if !maximized && !fullscreen => {
            windowed_placement(bounds)
        }
        (_, Some(previous)) => previous.clone(),
        (current, None) => windowed_placement(current.get_bounds()),
    };
    WindowPlacement {
        maximized,
        fullscreen,
        display,
        ..windowed
    }
}

fn windowed_placement(bounds: Bounds<Pixels>) -> WindowPlacement {
    WindowPlacement {
        x: Some(f32::from(bounds.origin.x).round() as i32),
        y: Some(f32::from(bounds.origin.y).round() as i32),
        width: f32::from(bounds.size.width).round() as u32,
        height: f32::from(bounds.size.height).round() as u32,
        ..WindowPlacement::default()
    }
}

fn in_saved_state(saved: &WindowPlacement, bounds: Bounds<Pixels>) -> WindowBounds {
    if saved.fullscreen {
        WindowBounds::Fullscreen(bounds)
    } else if saved.maximized {
        WindowBounds::Maximized(bounds)
    } else {
        WindowBounds::Windowed(bounds)
    }
}

fn place(
    saved: &WindowPlacement,
    screens: &[Screen],
    primary: Option<DisplayId>,
) -> (Option<DisplayId>, Bounds<Pixels>) {
    let size = saved_size(saved);
    let main = screens
        .iter()
        .find(|screen| Some(screen.id) == primary)
        .or(screens.first());
    let saved_screen = saved.display.as_ref().and_then(|uuid| {
        screens
            .iter()
            .find(|screen| screen.uuid.as_ref() == Some(uuid))
    });
    let home = if saved.display.is_some() {
        saved_screen
    } else {
        main
    };
    let display = saved_screen.map(|screen| screen.id);
    match (saved_origin(saved), home) {
        (Some(origin), Some(screen))
            if is_mostly_inside(&Bounds::new(origin, size), &screen.area) =>
        {
            (
                display,
                clamped_into(Bounds::new(origin, size), &screen.area),
            )
        }
        (None, Some(screen)) => (display, centered_on(size, screen)),
        (origin, _) => match main {
            Some(screen) => (None, centered_on(size, screen)),
            None => (None, Bounds::new(origin.unwrap_or_default(), size)),
        },
    }
}

fn saved_size(saved: &WindowPlacement) -> Size<Pixels> {
    let size = if saved.width == 0 || saved.height == 0 {
        DEFAULT_SIZE
    } else {
        size(px(saved.width as f32), px(saved.height as f32))
    };
    size.max(&MINIMUM_SIZE)
}

fn saved_origin(saved: &WindowPlacement) -> Option<Point<Pixels>> {
    let (x, y) = saved.x.zip(saved.y)?;
    Some(point(px(x as f32), px(y as f32)))
}

fn centered_on(size: Size<Pixels>, screen: &Screen) -> Bounds<Pixels> {
    Bounds::centered_at(screen.area.center(), size.min(&screen.area.size))
}

fn area(bounds: &Bounds<Pixels>) -> f32 {
    f32::from(bounds.size.width) * f32::from(bounds.size.height)
}

fn shared_area(bounds: &Bounds<Pixels>, other: &Bounds<Pixels>) -> f32 {
    area(&bounds.intersect(other))
}

fn is_mostly_inside(bounds: &Bounds<Pixels>, screen: &Bounds<Pixels>) -> bool {
    shared_area(bounds, screen) * 2. >= area(bounds)
}

fn clamped_into(bounds: Bounds<Pixels>, screen: &Bounds<Pixels>) -> Bounds<Pixels> {
    let size = bounds.size.min(&screen.size);
    let x = bounds
        .origin
        .x
        .min(screen.right() - size.width)
        .max(screen.origin.x);
    let y = bounds
        .origin
        .y
        .min(screen.bottom() - size.height)
        .max(screen.origin.y);
    Bounds::new(point(x, y), size)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(id: u64, uuid: Option<&str>, x: f32, y: f32, width: f32, height: f32) -> Screen {
        Screen {
            id: DisplayId::new(id),
            uuid: uuid.map(str::to_string),
            area: bounds(x, y, width, height),
        }
    }

    fn bounds(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
    }

    fn saved(x: i32, y: i32, width: u32, height: u32, display: Option<&str>) -> WindowPlacement {
        WindowPlacement {
            x: Some(x),
            y: Some(y),
            width,
            height,
            display: display.map(str::to_string),
            ..WindowPlacement::default()
        }
    }

    fn sized(width: u32, height: u32, display: Option<&str>) -> WindowPlacement {
        WindowPlacement {
            width,
            height,
            display: display.map(str::to_string),
            ..WindowPlacement::default()
        }
    }

    fn two_screens() -> Vec<Screen> {
        vec![
            screen(1, Some("left"), 0., 0., 1920., 1080.),
            screen(2, Some("right"), 1920., 0., 2560., 1440.),
        ]
    }

    fn primary() -> Option<DisplayId> {
        Some(DisplayId::new(1))
    }

    fn windowed() -> WindowState {
        WindowState::default()
    }

    #[test]
    fn keeps_a_window_that_fits_on_its_display() {
        let placed = place(
            &saved(2100, 100, 1200, 800, Some("right")),
            &two_screens(),
            primary(),
        );

        assert_eq!(
            placed,
            (Some(DisplayId::new(2)), bounds(2100., 100., 1200., 800.))
        );
    }

    #[test]
    fn pulls_a_window_that_overflows_its_display_back_inside() {
        let placed = place(
            &saved(1000, 500, 1200, 800, Some("left")),
            &two_screens(),
            primary(),
        );

        assert_eq!(
            placed,
            (Some(DisplayId::new(1)), bounds(720., 280., 1200., 800.))
        );
    }

    #[test]
    fn shrinks_a_window_larger_than_its_display() {
        let placed = place(
            &saved(-50, -20, 2000, 1100, Some("left")),
            &two_screens(),
            primary(),
        );

        assert_eq!(
            placed,
            (Some(DisplayId::new(1)), bounds(0., 0., 1920., 1080.))
        );
    }

    #[test]
    fn centers_on_the_primary_display_when_the_saved_one_is_gone() {
        let placed = place(
            &saved(5000, 100, 1200, 800, Some("unplugged")),
            &two_screens(),
            primary(),
        );

        assert_eq!(placed, (None, bounds(360., 140., 1200., 800.)));
    }

    #[test]
    fn centers_on_the_primary_display_when_mostly_off_screen() {
        let placed = place(
            &saved(1500, 900, 1200, 800, Some("left")),
            &two_screens(),
            primary(),
        );

        assert_eq!(placed, (None, bounds(360., 140., 1200., 800.)));
    }

    #[test]
    fn centers_far_away_bounds_with_their_size_clamped_to_the_primary_display() {
        let placed = place(
            &saved(-90_000, 70_000, 3000, 2000, None),
            &two_screens(),
            primary(),
        );

        assert_eq!(placed, (None, bounds(0., 0., 1920., 1080.)));
    }

    #[test]
    fn measures_a_window_without_a_reported_display_against_the_primary_one() {
        let inside = place(&saved(100, 200, 1200, 800, None), &two_screens(), primary());
        let mostly_on_the_other = place(
            &saved(1800, 200, 1200, 800, None),
            &two_screens(),
            primary(),
        );

        assert_eq!(inside, (None, bounds(100., 200., 1200., 800.)));
        assert_eq!(mostly_on_the_other, (None, bounds(360., 140., 1200., 800.)));
    }

    #[test]
    fn leaves_the_choice_of_display_to_the_system_when_displays_share_an_origin() {
        let screens = vec![
            screen(0, None, 0., 0., 1280., 800.),
            screen(1, None, 0., 0., 1920., 1080.),
            screen(2, None, 0., 0., 1920., 1080.),
        ];

        let small = place(
            &saved(1, 22, 1077, 666, None),
            &screens,
            Some(DisplayId::new(0)),
        );
        let large = place(
            &saved(0, 0, 1800, 1000, None),
            &screens,
            Some(DisplayId::new(0)),
        );

        assert_eq!(small, (None, bounds(1., 22., 1077., 666.)));
        assert_eq!(large, (None, bounds(0., 0., 1280., 800.)));
    }

    #[test]
    fn falls_back_to_the_first_display_without_a_primary_one() {
        let placed = place(
            &saved(9000, 9000, 1200, 800, None),
            &two_screens()[1..],
            None,
        );

        assert_eq!(placed, (None, bounds(2600., 320., 1200., 800.)));
    }

    #[test]
    fn centers_a_window_saved_without_a_position_on_its_display() {
        let on_its_display = place(&sized(1200, 800, Some("right")), &two_screens(), primary());
        let on_the_primary = place(&sized(1200, 800, None), &two_screens(), primary());
        let display_gone = place(
            &sized(3000, 2000, Some("unplugged")),
            &two_screens(),
            primary(),
        );

        assert_eq!(
            on_its_display,
            (Some(DisplayId::new(2)), bounds(2600., 320., 1200., 800.))
        );
        assert_eq!(on_the_primary, (None, bounds(360., 140., 1200., 800.)));
        assert_eq!(display_gone, (None, bounds(0., 0., 1920., 1080.)));
    }

    #[test]
    fn uses_the_default_size_for_an_empty_one_and_never_goes_below_the_minimum() {
        let empty = place(&saved(0, 0, 0, 0, None), &two_screens(), primary());
        let tiny = place(&saved(10, 10, 20, 30, None), &two_screens(), primary());

        assert_eq!(empty.1.size, DEFAULT_SIZE);
        assert_eq!(tiny.1, bounds(10., 10., 960., 600.));
    }

    #[test]
    fn keeps_the_saved_bounds_when_no_display_is_known() {
        let placed = place(&saved(40, 60, 1200, 800, Some("left")), &[], None);
        let without_position = place(&sized(1200, 800, None), &[], None);

        assert_eq!(placed, (None, bounds(40., 60., 1200., 800.)));
        assert_eq!(without_position, (None, bounds(0., 0., 1200., 800.)));
    }

    #[test]
    fn opens_in_the_saved_state() {
        let area = bounds(1., 2., 1200., 800.);
        let maximized = WindowPlacement {
            maximized: true,
            ..WindowPlacement::default()
        };
        let fullscreen = WindowPlacement {
            maximized: true,
            fullscreen: true,
            ..WindowPlacement::default()
        };

        assert_eq!(
            in_saved_state(&WindowPlacement::default(), area),
            WindowBounds::Windowed(area)
        );
        assert_eq!(
            in_saved_state(&maximized, area),
            WindowBounds::Maximized(area)
        );
        assert_eq!(
            in_saved_state(&fullscreen, area),
            WindowBounds::Fullscreen(area)
        );
    }

    #[test]
    fn records_the_bounds_of_a_windowed_window() {
        let placement = placement_of(
            None,
            WindowBounds::Windowed(bounds(10.4, -20.6, 1200., 799.5)),
            windowed(),
            Some("left".to_string()),
        );

        assert_eq!(placement, saved(10, -21, 1200, 800, Some("left")));
    }

    #[test]
    fn keeps_the_windowed_bounds_while_maximized_or_fullscreen() {
        let previous = saved(100, 50, 1200, 800, None);
        let screen = bounds(0., 0., 1920., 1080.);
        let maximized = WindowState {
            maximized: true,
            fullscreen: false,
        };
        let fullscreen = WindowState {
            maximized: false,
            fullscreen: true,
        };

        let reported_maximized = placement_of(
            Some(&previous),
            WindowBounds::Maximized(screen),
            windowed(),
            None,
        );
        let zoomed_with_windowed_bounds = placement_of(
            Some(&previous),
            WindowBounds::Windowed(screen),
            maximized,
            None,
        );
        let fullscreen_with_windowed_bounds = placement_of(
            Some(&previous),
            WindowBounds::Windowed(screen),
            fullscreen,
            None,
        );
        let reported_fullscreen = placement_of(
            Some(&previous),
            WindowBounds::Fullscreen(screen),
            windowed(),
            None,
        );

        for maximized in [reported_maximized, zoomed_with_windowed_bounds] {
            assert_eq!(
                maximized,
                WindowPlacement {
                    maximized: true,
                    ..previous.clone()
                }
            );
        }
        for fullscreen in [fullscreen_with_windowed_bounds, reported_fullscreen] {
            assert_eq!(
                fullscreen,
                WindowPlacement {
                    fullscreen: true,
                    ..previous.clone()
                }
            );
        }
    }

    #[test]
    fn uses_the_current_bounds_when_maximized_before_any_was_recorded() {
        let placement = placement_of(
            None,
            WindowBounds::Windowed(bounds(0., 0., 1920., 1080.)),
            WindowState {
                maximized: true,
                fullscreen: false,
            },
            None,
        );

        assert_eq!(
            placement,
            WindowPlacement {
                maximized: true,
                ..saved(0, 0, 1920, 1080, None)
            }
        );
    }

    #[test]
    fn forgets_the_position_where_the_system_cannot_restore_it() {
        let placement = saved(301, 172, 1200, 800, Some("left"));

        assert_eq!(kept_position(placement.clone(), true), placement);
        assert_eq!(
            kept_position(placement, false),
            sized(1200, 800, Some("left"))
        );
    }
}
