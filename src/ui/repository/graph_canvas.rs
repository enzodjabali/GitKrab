use gpui_kit::{
    BorderStyle, Bounds, ContentMask, Hsla, PathBuilder, Pixels, Point, SharedString, Window, fill,
    point, px, quad, size,
};

use crate::graph::GraphRow;
use crate::theme::{Palette, mix};
use crate::ui::avatar::paint_identicon;

pub const ROW_HEIGHT: f32 = 28.;
pub const LANE_WIDTH: f32 = 22.;
pub const GRAPH_PADDING: f32 = 6.;
pub const BAND_INSET: f32 = 3.;
const NODE_DIAMETER: f32 = 22.;
const MERGE_DIAMETER: f32 = 12.;
const RING_WIDTH: f32 = 2.;
const LINE_WIDTH: f32 = 2.;
const CORNER_RADIUS: f32 = 8.;
const TINT_AMOUNT: f32 = 0.1;
const SELECTED_TINT_AMOUNT: f32 = 0.5;
const MAX_VISIBLE_LANES: usize = 12;
const MIN_VISIBLE_LANES: usize = 4;

#[derive(Clone)]
pub enum NodeKind {
    Author(SharedString),
    Merge,
    WorkingTree,
    Stash,
}

#[derive(Clone, Copy)]
pub struct GraphColumn {
    pub width: Pixels,
    lane_spacing: f32,
}

impl GraphColumn {
    pub fn new(lane_count: usize, available_width: Pixels) -> Self {
        let lanes = lane_count.max(1);
        let width = available_width.clamp(
            Self::width_for(lanes.min(MIN_VISIBLE_LANES)),
            Self::width_for(lanes.min(MAX_VISIBLE_LANES)),
        );
        let lane_spacing = if lanes > 1 {
            (width.as_f32() - GRAPH_PADDING * 2. - LANE_WIDTH) / (lanes - 1) as f32
        } else {
            LANE_WIDTH
        };
        Self {
            width,
            lane_spacing,
        }
    }

    fn width_for(lanes: usize) -> Pixels {
        px(GRAPH_PADDING * 2. + lanes as f32 * LANE_WIDTH)
    }

    fn lane_center(&self, lane: usize) -> Pixels {
        px(GRAPH_PADDING + LANE_WIDTH / 2. + lane as f32 * self.lane_spacing)
    }
}

pub struct RowPainter {
    pub graph: GraphRow,
    pub node: NodeKind,
    pub palette: Palette,
    pub column: GraphColumn,
    pub graph_left: Pixels,
    pub connector_left: Option<Pixels>,
    pub selected: bool,
}

impl RowPainter {
    pub fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            self.paint_band(bounds, window);
            self.paint_connector(bounds, window);
            self.paint_lanes(bounds, window);
            self.paint_node(bounds, window);
        });
    }

    fn lane_x(&self, bounds: Bounds<Pixels>, lane: usize) -> Pixels {
        bounds.left() + self.graph_left + self.column.lane_center(lane)
    }

    fn middle(&self, bounds: Bounds<Pixels>) -> Pixels {
        bounds.top() + bounds.size.height / 2.
    }

    fn node_position(&self, bounds: Bounds<Pixels>) -> Point<Pixels> {
        point(self.lane_x(bounds, self.graph.lane), self.middle(bounds))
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
            self.palette.lane(self.graph.lane),
            amount,
        );
        let band = Bounds::from_corners(
            point(node.x, bounds.top() + px(BAND_INSET)),
            point(bounds.right(), bounds.bottom() - px(BAND_INSET)),
        );
        window.paint_quad(fill(band, color));
    }

    fn paint_connector(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        let Some(left) = self.connector_left else {
            return;
        };
        let node = self.node_position(bounds);
        let start = point(bounds.left() + left, node.y);
        stroke(window, self.palette.lane(self.graph.lane), |path| {
            path.move_to(start);
            path.line_to(node);
        });
    }

    fn paint_lanes(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        let node = self.node_position(bounds);
        let top = bounds.top();
        let bottom = bounds.bottom();
        let corner = |x: Pixels| px(CORNER_RADIUS).min((x - node.x).abs());

        for lane in &self.graph.passing {
            let x = self.lane_x(bounds, *lane);
            stroke(window, self.palette.lane(*lane), |path| {
                path.move_to(point(x, top));
                path.line_to(point(x, bottom));
            });
        }

        for lane in &self.graph.incoming {
            let x = self.lane_x(bounds, *lane);
            stroke(window, self.palette.lane(*lane), |path| {
                path.move_to(point(x, top));
                if *lane == self.graph.lane {
                    path.line_to(node);
                } else {
                    let radius = corner(x);
                    let toward_node = if x > node.x { -radius } else { radius };
                    path.line_to(point(x, node.y - radius));
                    path.curve_to(point(x + toward_node, node.y), point(x, node.y));
                    path.line_to(node);
                }
            });
        }

        for lane in &self.graph.outgoing {
            let x = self.lane_x(bounds, *lane);
            stroke(window, self.palette.lane(*lane), |path| {
                path.move_to(node);
                if *lane == self.graph.lane {
                    path.line_to(point(x, bottom));
                } else {
                    let radius = corner(x);
                    let toward_node = if x > node.x { -radius } else { radius };
                    path.line_to(point(x + toward_node, node.y));
                    path.curve_to(point(x, node.y + radius), point(x, node.y));
                    path.line_to(point(x, bottom));
                }
            });
        }
    }

    fn paint_node(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        let center = self.node_position(bounds);
        let color = self.palette.lane(self.graph.lane);
        match &self.node {
            NodeKind::Author(seed) => {
                let ring = circle_bounds(center, NODE_DIAMETER);
                window.paint_quad(fill(ring, color).corner_radii(px(NODE_DIAMETER / 2.)));
                let avatar = circle_bounds(center, NODE_DIAMETER - RING_WIDTH * 2.);
                paint_identicon(avatar, seed, self.palette.avatar, window);
            }
            NodeKind::Merge => {
                let dot = circle_bounds(center, MERGE_DIAMETER);
                window.paint_quad(fill(dot, color).corner_radii(px(MERGE_DIAMETER / 2.)));
            }
            NodeKind::WorkingTree => {
                self.paint_dashed_node(center, NODE_DIAMETER / 2., color, window);
            }
            NodeKind::Stash => {
                self.paint_dashed_node(center, 4., color, window);
            }
        }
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

fn stroke(window: &mut Window, color: Hsla, draw: impl FnOnce(&mut PathBuilder)) {
    let mut path = PathBuilder::stroke(px(LINE_WIDTH));
    draw(&mut path);
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_graph_with_few_lanes_keeps_the_full_lane_width() {
        let column = GraphColumn::new(3, Pixels::MAX);

        assert_eq!(column.width, px(GRAPH_PADDING * 2. + 3. * LANE_WIDTH));
        assert_eq!(
            column.lane_center(2) - column.lane_center(1),
            px(LANE_WIDTH)
        );
    }

    #[test]
    fn every_lane_of_a_wide_graph_shows_its_whole_node_inside_the_column() {
        let widest = GraphColumn::new(MAX_VISIBLE_LANES, Pixels::MAX).width;
        for lane_count in 1..=60 {
            for available_width in [Pixels::MAX, px(150.), px(0.)] {
                let column = GraphColumn::new(lane_count, available_width);
                let last = column.lane_center(lane_count - 1);

                assert!(column.width <= widest);
                assert!(column.lane_center(0) - px(NODE_DIAMETER / 2.) >= px(0.));
                assert!(last + px(NODE_DIAMETER / 2.) <= column.width);
                if lane_count > 1 {
                    assert!(column.lane_center(1) > column.lane_center(0));
                }
            }
        }
    }

    #[test]
    fn a_narrow_column_squeezes_its_lanes_into_the_width_it_gets() {
        let column = GraphColumn::new(8, px(120.));

        assert_eq!(column.width, px(120.));
        assert!(column.lane_center(7) + px(NODE_DIAMETER / 2.) <= column.width);
    }
}
