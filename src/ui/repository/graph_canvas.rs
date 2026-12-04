use std::sync::Arc;

use gpui_kit::{
    BorderStyle, Bounds, ContentMask, Hsla, PathBuilder, Pixels, Point, RenderImage, Window, fill,
    linear_color_stop, linear_gradient, point, px, quad, size,
};

use crate::graph::GraphRow;
use crate::theme::{Palette, mix};
use crate::ui::avatar::paint_avatar;

pub const ROW_HEIGHT: f32 = 28.;
pub const BAND_INSET: f32 = 3.;
const LANE_WIDTH: f32 = 22.;
const GRAPH_PADDING: f32 = 6.;
pub const NODE_DIAMETER: f32 = 22.;
const MERGE_DIAMETER: f32 = 12.;
const RING_WIDTH: f32 = 2.;
pub const NODE_AVATAR_DIAMETER: f32 = NODE_DIAMETER - RING_WIDTH * 2.;
const LINE_WIDTH: f32 = 2.;
const CONNECTOR_WIDTH: f32 = 1.;
const CONNECTOR_OPACITY: f32 = 0.45;
const CORNER_RADIUS: f32 = 8.;
const TINT_AMOUNT: f32 = 0.1;
const SELECTED_TINT_AMOUNT: f32 = 0.5;
const DOT_LENGTH: f32 = 2.;
const DOT_GAP: f32 = 2.;
const OVERFLOW_WIDTH: f32 = 30.;
const OVERFLOW_SHADE_WIDTH: f32 = 8.;
const OVERFLOW_SHADE_OPACITY: f32 = 0.8;
const PINNED_DIMMING: f32 = 0.45;
const SCROLL_THUMB_MIN_WIDTH: f32 = 24.;

#[derive(Clone, Copy)]
pub enum NodeKind<'a> {
    Author(&'a str, Option<&'a Arc<RenderImage>>),
    Merge,
    WorkingTree,
    Stash,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Segment {
    Incoming,
    Passing,
    Outgoing,
}

#[derive(Clone, Copy)]
pub struct Connector {
    pub left: Pixels,
    pub strong: bool,
}

pub fn lanes_width(lane_count: usize) -> Pixels {
    px(GRAPH_PADDING * 2. + lane_count as f32 * LANE_WIDTH)
}

fn lane_center(lane: usize) -> Pixels {
    px(GRAPH_PADDING + LANE_WIDTH / 2. + lane as f32 * LANE_WIDTH)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GraphColumn {
    pub width: Pixels,
    lane_count: usize,
    first_lane: usize,
}

impl GraphColumn {
    pub fn new(width: Pixels, lane_count: usize, first_lane: usize) -> Self {
        let column = Self {
            width,
            lane_count,
            first_lane: 0,
        };
        Self {
            first_lane: first_lane.min(column.last_first_lane()),
            ..column
        }
    }

    pub fn narrowest() -> Pixels {
        lanes_width(1) + px(OVERFLOW_WIDTH * 2.)
    }

    pub fn width_showing(lanes: usize, lane_count: usize) -> Pixels {
        if lane_count > lanes {
            lanes_width(lanes) + px(OVERFLOW_WIDTH)
        } else {
            lanes_width(lane_count)
        }
    }

    pub fn is_clipped(&self) -> bool {
        lanes_width(self.lane_count) > self.width
    }

    pub fn first_lane(&self) -> usize {
        self.first_lane
    }

    pub fn last_first_lane(&self) -> usize {
        if !self.is_clipped() {
            return 0;
        }
        self.lane_count.saturating_sub(self.fitting(true, false))
    }

    pub fn scrolled(&self, position: f32, distance: Pixels) -> f32 {
        (position + distance.as_f32() / LANE_WIDTH).clamp(0., self.last_first_lane() as f32)
    }

    pub fn scrollbar_thumb(&self) -> (Pixels, Pixels) {
        let shown = self.width.as_f32() / lanes_width(self.lane_count).as_f32();
        let width = (self.width * shown.min(1.))
            .max(px(SCROLL_THUMB_MIN_WIDTH))
            .min(self.width);
        let last = self.last_first_lane();
        if last == 0 {
            return (px(0.), width);
        }
        let left = (self.width - width) * (self.first_lane as f32 / last as f32);
        (left, width)
    }

    pub fn position_at_thumb(&self, thumb_left: Pixels) -> f32 {
        let (_, width) = self.scrollbar_thumb();
        let track = (self.width - width).as_f32();
        if track <= 0. {
            return 0.;
        }
        (thumb_left.as_f32() / track).clamp(0., 1.) * self.last_first_lane() as f32
    }

    fn fitting(&self, left_strip: bool, right_strip: bool) -> usize {
        let left = if left_strip { OVERFLOW_WIDTH } else { 0. };
        let right = if right_strip {
            OVERFLOW_WIDTH + GRAPH_PADDING
        } else {
            GRAPH_PADDING * 2.
        };
        ((self.width.as_f32() - left - right) / LANE_WIDTH)
            .floor()
            .max(0.) as usize
    }

    fn shown(&self) -> (usize, bool) {
        let left_strip = self.first_lane > 0;
        let remaining = self.lane_count.saturating_sub(self.first_lane);
        if self.fitting(left_strip, false) >= remaining {
            (remaining, false)
        } else {
            (self.fitting(left_strip, true), true)
        }
    }

    fn lanes_left(&self) -> Pixels {
        if self.first_lane > 0 {
            px(OVERFLOW_WIDTH)
        } else {
            px(0.)
        }
    }

    fn lanes_right(&self) -> Pixels {
        match self.shown() {
            (count, true) => self.lanes_left() + px(GRAPH_PADDING + count as f32 * LANE_WIDTH),
            (_, false) => self.width,
        }
    }

    fn lane_x(&self, lane: usize) -> Pixels {
        self.lanes_left() + lane_center(lane) - px(self.first_lane as f32 * LANE_WIDTH)
    }

    fn shows_line_between(&self, from: Pixels, to: Pixels) -> bool {
        let half_width = px(LINE_WIDTH / 2.);
        from.min(to) - half_width < self.lanes_right()
            && from.max(to) + half_width > self.lanes_left()
    }

    pub fn node_x(&self, lane: usize) -> (Pixels, bool) {
        let (count, _) = self.shown();
        if lane < self.first_lane {
            (px(OVERFLOW_WIDTH / 2.), true)
        } else if lane >= self.first_lane + count {
            (self.width - px(OVERFLOW_WIDTH / 2.), true)
        } else {
            (self.lane_x(lane), false)
        }
    }
}

pub struct RowPainter<'a> {
    pub graph: &'a GraphRow,
    pub node: NodeKind<'a>,
    pub palette: Palette,
    pub graph_left: Pixels,
    pub column: GraphColumn,
    pub connector: Option<Connector>,
    pub dotted: Option<(usize, Segment)>,
    pub selected: bool,
}

impl RowPainter<'_> {
    pub fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        let graph_left = bounds.left() + self.graph_left;
        let lanes = Bounds::from_corners(
            point(graph_left + self.column.lanes_left(), bounds.top()),
            point(graph_left + self.column.lanes_right(), bounds.bottom()),
        );
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            self.paint_band(bounds, window);
            self.paint_connector(bounds, window);
            window.with_content_mask(Some(ContentMask { bounds: lanes }), |window| {
                self.paint_lanes(bounds, window);
            });
            if self.column.is_clipped() {
                self.paint_overflow(bounds, lanes, window);
            }
            self.paint_node(bounds, window);
        });
    }

    fn lane_x(&self, bounds: Bounds<Pixels>, lane: usize) -> Pixels {
        bounds.left() + self.graph_left + self.column.lane_x(lane)
    }

    fn is_pinned(&self) -> bool {
        self.column.node_x(self.graph.lane()).1
    }

    fn is_dotted(&self, lane: usize, segment: Segment) -> bool {
        self.dotted == Some((lane, segment))
    }

    fn middle(&self, bounds: Bounds<Pixels>) -> Pixels {
        bounds.top() + bounds.size.height / 2.
    }

    fn node_position(&self, bounds: Bounds<Pixels>) -> Point<Pixels> {
        let (x, _) = self.column.node_x(self.graph.lane());
        point(bounds.left() + self.graph_left + x, self.middle(bounds))
    }

    fn paint_band(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        let node = self.node_position(bounds);
        let amount = if self.selected {
            SELECTED_TINT_AMOUNT
        } else {
            TINT_AMOUNT
        };
        let color = mix(
            self.palette.canvas,
            self.palette.lane(self.graph.lane()),
            amount,
        );
        let band = Bounds::from_corners(
            point(node.x, bounds.top() + px(BAND_INSET)),
            point(bounds.right(), bounds.bottom() - px(BAND_INSET)),
        );
        window.paint_quad(fill(band, color));
    }

    fn paint_connector(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        let Some(connector) = self.connector else {
            return;
        };
        let node = self.node_position(bounds);
        let start = point(bounds.left() + connector.left, node.y);
        let color = self.palette.lane(self.graph.lane());
        let (width, color) = if connector.strong {
            (LINE_WIDTH, color)
        } else {
            (CONNECTOR_WIDTH, color.opacity(CONNECTOR_OPACITY))
        };
        let mut path = PathBuilder::stroke(px(width));
        path.move_to(start);
        path.line_to(node);
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
    }

    fn paint_overflow(&self, bounds: Bounds<Pixels>, lanes: Bounds<Pixels>, window: &mut Window) {
        let shade = self.palette.separator.opacity(OVERFLOW_SHADE_OPACITY);
        let clear = shade.opacity(0.);
        let shade_width = px(OVERFLOW_SHADE_WIDTH);
        if self.column.first_lane() > 0 {
            let edge = Bounds::from_corners(
                lanes.origin,
                point(lanes.left() + shade_width, lanes.bottom()),
            );
            let gradient = linear_gradient(
                90.,
                linear_color_stop(shade, 0.),
                linear_color_stop(clear, 1.),
            );
            window.paint_quad(fill(edge, gradient));
        }
        if lanes.right() < bounds.right() {
            let edge = Bounds::from_corners(
                point(lanes.right() - shade_width, lanes.top()),
                lanes.bottom_right(),
            );
            let gradient = linear_gradient(
                90.,
                linear_color_stop(clear, 0.),
                linear_color_stop(shade, 1.),
            );
            window.paint_quad(fill(edge, gradient));
        }
        if !self.is_pinned() {
            return;
        }
        let node = self.node_position(bounds);
        let edge = if node.x < lanes.left() {
            lanes.left()
        } else {
            lanes.right()
        };
        let joined = self.graph.incoming().chain(self.graph.outgoing());
        for lane in joined.filter(|lane| !self.column.node_x(*lane).1) {
            let color = self.palette.lane(lane).opacity(1. - PINNED_DIMMING);
            stroke(window, color, false, |path| {
                path.move_to(point(edge, node.y));
                path.line_to(node);
            });
        }
    }

    fn paint_lanes(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        let node = self.node_position(bounds);
        let top = bounds.top();
        let bottom = bounds.bottom();
        let corner = |x: Pixels| px(CORNER_RADIUS).min((x - node.x).abs());

        for lane in self.graph.passing() {
            self.paint_straight(bounds, lane, Segment::Passing, top, bottom, window);
        }

        for lane in self.graph.incoming() {
            if lane == self.graph.lane() {
                self.paint_straight(bounds, lane, Segment::Incoming, top, node.y, window);
            } else if self.joins_shown_lanes(lane) {
                let x = self.lane_x(bounds, lane);
                let dotted = self.is_dotted(lane, Segment::Incoming);
                stroke(window, self.palette.lane(lane), dotted, |path| {
                    let radius = corner(x);
                    let toward_node = if x > node.x { -radius } else { radius };
                    path.move_to(point(x, top));
                    path.line_to(point(x, node.y - radius));
                    path.curve_to(point(x + toward_node, node.y), point(x, node.y));
                    path.line_to(node);
                });
            }
        }

        for lane in self.graph.outgoing() {
            if lane == self.graph.lane() {
                self.paint_straight(bounds, lane, Segment::Outgoing, node.y, bottom, window);
            } else if self.joins_shown_lanes(lane) {
                let x = self.lane_x(bounds, lane);
                let dotted = self.is_dotted(lane, Segment::Outgoing);
                stroke(window, self.palette.lane(lane), dotted, |path| {
                    let radius = corner(x);
                    let toward_node = if x > node.x { -radius } else { radius };
                    path.move_to(node);
                    path.line_to(point(x + toward_node, node.y));
                    path.curve_to(point(x, node.y + radius), point(x, node.y));
                    path.line_to(point(x, bottom));
                });
            }
        }
    }

    fn joins_shown_lanes(&self, lane: usize) -> bool {
        let (node_x, _) = self.column.node_x(self.graph.lane());
        self.column
            .shows_line_between(self.column.lane_x(lane), node_x)
    }

    fn paint_straight(
        &self,
        bounds: Bounds<Pixels>,
        lane: usize,
        segment: Segment,
        top: Pixels,
        bottom: Pixels,
        window: &mut Window,
    ) {
        let column_x = self.column.lane_x(lane);
        if !self.column.shows_line_between(column_x, column_x) {
            return;
        }
        let x = self.lane_x(bounds, lane);
        let color = self.palette.lane(lane);
        if self.is_dotted(lane, segment) {
            stroke(window, color, true, |path| {
                path.move_to(point(x, top));
                path.line_to(point(x, bottom));
            });
            return;
        }
        let half_width = px(LINE_WIDTH / 2.);
        let line = Bounds::from_corners(point(x - half_width, top), point(x + half_width, bottom));
        window.paint_quad(fill(line, color));
    }

    fn paint_node(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        let center = self.node_position(bounds);
        let color = self.palette.lane(self.graph.lane());
        self.paint_node_at(center, color, window);
        if self.is_pinned() {
            let diameter = match self.node {
                NodeKind::Merge => MERGE_DIAMETER,
                _ => NODE_DIAMETER,
            };
            let dimming = self.palette.canvas.opacity(PINNED_DIMMING);
            window.paint_quad(
                fill(circle_bounds(center, diameter), dimming).corner_radii(px(diameter / 2.)),
            );
        }
    }

    fn paint_node_at(&self, center: Point<Pixels>, color: Hsla, window: &mut Window) {
        match self.node {
            NodeKind::Author(seed, image) => {
                let ring = circle_bounds(center, NODE_DIAMETER);
                window.paint_quad(fill(ring, color).corner_radii(px(NODE_DIAMETER / 2.)));
                let avatar = circle_bounds(center, NODE_AVATAR_DIAMETER);
                paint_avatar(avatar, image, seed, self.palette.avatar, window);
            }
            NodeKind::Merge => {
                let dot = circle_bounds(center, MERGE_DIAMETER);
                window.paint_quad(fill(dot, color).corner_radii(px(MERGE_DIAMETER / 2.)));
            }
            NodeKind::WorkingTree => {
                self.paint_dotted_node(center, color, window);
            }
            NodeKind::Stash => {
                self.paint_dashed_node(center, 4., color, window);
            }
        }
    }

    fn paint_dotted_node(&self, center: Point<Pixels>, color: Hsla, window: &mut Window) {
        let disc = circle_bounds(center, NODE_DIAMETER);
        window.paint_quad(fill(disc, self.palette.canvas).corner_radii(px(NODE_DIAMETER / 2.)));
        let radius = px((NODE_DIAMETER - RING_WIDTH) / 2.);
        let radii = point(radius, radius);
        let top = point(center.x, center.y - radius);
        let bottom = point(center.x, center.y + radius);
        stroke(window, color, true, |path| {
            path.move_to(top);
            path.arc_to(radii, px(0.), false, true, bottom);
            path.arc_to(radii, px(0.), false, true, top);
        });
    }

    fn paint_dashed_node(
        &self,
        center: Point<Pixels>,
        corner_radius: f32,
        color: Hsla,
        window: &mut Window,
    ) {
        let bounds = circle_bounds(center, NODE_DIAMETER - 4.);
        window.paint_quad(quad(
            bounds,
            px(corner_radius),
            self.palette.canvas,
            px(RING_WIDTH),
            color,
            BorderStyle::Dashed,
        ));
    }
}

fn circle_bounds(center: Point<Pixels>, diameter: f32) -> Bounds<Pixels> {
    let radius = px(diameter / 2.);
    Bounds::new(
        point(center.x - radius, center.y - radius),
        size(px(diameter), px(diameter)),
    )
}

fn stroke(window: &mut Window, color: Hsla, dotted: bool, draw: impl FnOnce(&mut PathBuilder)) {
    let mut path = PathBuilder::stroke(px(LINE_WIDTH));
    if dotted {
        path = path.dash_array(&[px(DOT_LENGTH), px(DOT_GAP)]);
    }
    draw(&mut path);
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lanes_keep_one_spacing_whatever_their_number() {
        for lane in 0..60 {
            assert_eq!(lane_center(lane + 1) - lane_center(lane), px(LANE_WIDTH));
        }
        assert_eq!(lanes_width(3), px(GRAPH_PADDING * 2. + 3. * LANE_WIDTH));
    }

    #[test]
    fn a_column_as_wide_as_its_lanes_shows_every_node_in_its_own_lane() {
        for lane_count in 1..=60 {
            let column = GraphColumn::new(lanes_width(lane_count), lane_count, 5);

            assert!(!column.is_clipped());
            assert_eq!(column.first_lane(), 0);
            assert!(lane_center(0) - px(NODE_DIAMETER / 2.) >= px(0.));
            for lane in 0..lane_count {
                assert_eq!(column.node_x(lane), (lane_center(lane), false));
            }
        }
    }

    #[test]
    fn nodes_of_lanes_cut_off_by_a_narrow_column_are_pinned_to_its_edge() {
        let column = GraphColumn::new(px(150.), 30, 0);
        let pinned_x = px(150. - OVERFLOW_WIDTH / 2.);

        assert!(column.is_clipped());
        assert_eq!(column.node_x(0), (lane_center(0), false));
        assert_eq!(column.node_x(4), (lane_center(4), false));
        assert_eq!(column.node_x(5), (pinned_x, true));
        assert_eq!(column.node_x(29), (pinned_x, true));
        assert!(lane_center(4) + px(NODE_DIAMETER / 2.) <= column.lanes_right());
        assert!(lane_center(5) - px(LINE_WIDTH) > column.lanes_right());
        assert!(column.lanes_right() <= px(150. - OVERFLOW_WIDTH));
    }

    #[test]
    fn a_column_sized_to_show_some_lanes_shows_exactly_those_lanes_whole() {
        for shown in 1..=12 {
            let column = GraphColumn::new(GraphColumn::width_showing(shown, 30), 30, 0);

            assert!(column.is_clipped());
            assert!(!column.node_x(shown - 1).1);
            assert!(column.node_x(shown).1);
        }
        let all = GraphColumn::new(GraphColumn::width_showing(12, 7), 7, 0);
        assert!(!all.is_clipped());
        assert_eq!(all.width, lanes_width(7));
    }

    #[test]
    fn the_narrowest_column_still_shows_one_lane_wherever_it_is_scrolled() {
        for first_lane in [0, 10, 39] {
            let column = GraphColumn::new(GraphColumn::narrowest(), 40, first_lane);
            let (x, pinned) = column.node_x(column.first_lane());

            assert!(column.is_clipped());
            assert!(!pinned);
            assert!(x - px(NODE_DIAMETER / 2.) >= column.lanes_left());
            assert!(x + px(NODE_DIAMETER / 2.) <= column.lanes_right());
        }
    }

    #[test]
    fn scrolling_shows_later_lanes_and_pins_the_earlier_ones_to_the_left_edge() {
        let column = GraphColumn::new(px(150.), 30, 4);
        let (x, pinned) = column.node_x(4);

        assert_eq!(column.node_x(3), (px(OVERFLOW_WIDTH / 2.), true));
        assert_eq!(column.node_x(0), (px(OVERFLOW_WIDTH / 2.), true));
        assert!(!pinned);
        assert_eq!(x, px(OVERFLOW_WIDTH) + lane_center(0));
        assert!(column.node_x(29).1);
        assert_eq!(column.node_x(29).0, px(150. - OVERFLOW_WIDTH / 2.));
    }

    #[test]
    fn scrolled_to_the_end_the_last_lanes_show_whole_without_a_right_strip() {
        let column = GraphColumn::new(px(150.), 30, usize::MAX);
        let last = column.last_first_lane();

        assert_eq!(column.first_lane(), last);
        assert!(!column.node_x(29).1);
        assert!(column.node_x(last - 1).1);
        assert_eq!(column.lanes_right(), column.width);
        assert!(column.node_x(29).0 + px(NODE_DIAMETER / 2.) <= column.width);
        assert!(GraphColumn::new(px(150.), 30, last - 1).node_x(29).1);
    }

    #[test]
    fn scrolling_moves_by_whole_lanes_and_stays_within_the_graph() {
        let column = GraphColumn::new(px(150.), 30, 0);
        let last = column.last_first_lane() as f32;

        assert_eq!(column.scrolled(2., px(LANE_WIDTH)), 3.);
        assert_eq!(column.scrolled(2., px(LANE_WIDTH / 2.)), 2.5);
        assert_eq!(column.scrolled(1., px(-1000.)), 0.);
        assert_eq!(column.scrolled(1., px(100_000.)), last);
        let wide = GraphColumn::new(lanes_width(30), 30, 0);
        assert_eq!(wide.last_first_lane(), 0);
        assert_eq!(wide.scrolled(0., px(500.)), 0.);
    }

    #[test]
    fn the_scrollbar_thumb_follows_the_first_lane_and_dragging_it_comes_back_to_it() {
        let start = GraphColumn::new(px(200.), 40, 0);
        let (left, width) = start.scrollbar_thumb();
        assert_eq!(left, px(0.));
        assert!(width < start.width && width >= px(SCROLL_THUMB_MIN_WIDTH));

        let end = GraphColumn::new(px(200.), 40, usize::MAX);
        let (left, width) = end.scrollbar_thumb();
        assert_eq!(left + width, end.width);

        for first_lane in 0..=start.last_first_lane() {
            let column = GraphColumn::new(px(200.), 40, first_lane);
            let (left, _) = column.scrollbar_thumb();
            assert_eq!(column.position_at_thumb(left).round() as usize, first_lane);
        }
        assert_eq!(start.position_at_thumb(px(-50.)), 0.);
        assert_eq!(
            start.position_at_thumb(px(5000.)),
            start.last_first_lane() as f32
        );
    }

    #[test]
    fn only_lines_that_reach_the_shown_lanes_are_painted() {
        let column = GraphColumn::new(px(150.), 30, 4);
        let straight = |lane: usize| {
            let x = column.lane_x(lane);
            column.shows_line_between(x, x)
        };
        let joined = |lane: usize, node_lane: usize| {
            column.shows_line_between(column.lane_x(lane), column.node_x(node_lane).0)
        };

        assert!(!straight(0));
        assert!(!straight(3));
        assert!(straight(4));
        assert!(straight(6));
        assert!(!straight(7));
        assert!(!straight(29));
        assert!(joined(1, 5));
        assert!(joined(12, 5));
        assert!(joined(5, 20));
        assert!(!joined(0, 2));
        assert!(!joined(0, 1));
        assert!(!joined(25, 20));

        let wide = GraphColumn::new(lanes_width(8), 8, 0);
        for lane in 0..8 {
            let x = wide.lane_x(lane);
            assert!(wide.shows_line_between(x, x));
        }
    }

    #[test]
    fn the_dot_pattern_repeats_exactly_once_per_row_so_dotted_lines_join_up() {
        assert_eq!(ROW_HEIGHT % (DOT_LENGTH + DOT_GAP), 0.);
    }
}
