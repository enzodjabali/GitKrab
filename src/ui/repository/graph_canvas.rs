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
const NODE_DIAMETER: f32 = 22.;
const MERGE_DIAMETER: f32 = 10.;
const RING_WIDTH: f32 = 2.;
const LINE_WIDTH: f32 = 2.;
const CORNER_RADIUS: f32 = 8.;
const TINT_AMOUNT: f32 = 0.1;

#[derive(Clone)]
pub enum NodeKind {
    Author(SharedString),
    Merge,
    WorkingTree,
    Stash,
}

pub struct RowPainter {
    pub graph: GraphRow,
    pub node: NodeKind,
    pub palette: Palette,
    pub graph_left: Pixels,
    pub connector_left: Option<Pixels>,
    pub selected: bool,
}

pub fn graph_width(lane_count: usize) -> Pixels {
    px(GRAPH_PADDING * 2. + lane_count.max(1) as f32 * LANE_WIDTH)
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
        bounds.left()
            + self.graph_left
            + px(GRAPH_PADDING + LANE_WIDTH / 2. + lane as f32 * LANE_WIDTH)
    }

    fn middle(&self, bounds: Bounds<Pixels>) -> Pixels {
        bounds.top() + bounds.size.height / 2.
    }

    fn node_position(&self, bounds: Bounds<Pixels>) -> Point<Pixels> {
        point(self.lane_x(bounds, self.graph.lane), self.middle(bounds))
    }

    fn paint_band(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        let node = self.node_position(bounds);
        let color = if self.selected {
            self.palette.selection
        } else {
            mix(
                self.palette.canvas,
                self.palette.lane(self.graph.lane),
                TINT_AMOUNT,
            )
        };
        let band = Bounds::from_corners(
            point(node.x, bounds.top()),
            point(bounds.right(), bounds.bottom()),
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
        let radius = px(CORNER_RADIUS);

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
