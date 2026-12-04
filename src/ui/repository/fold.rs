use std::cmp::Ordering;
use std::f32::consts::FRAC_PI_2;
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::base::Easing;
use gpui_kit::component::{
    ActiveTheme, Icon, Sizable, VirtualList, VirtualListScrollHandle, v_virtual_list,
};
use gpui_kit::{
    AnyElement, App, Context, ElementId, Entity, InteractiveElement, IntoElement, ParentElement,
    Pixels, Render, Size, Styled, Window, div, px, radians, size,
};

use crate::theme::Palette;

const UNFOLD_DURATION: Duration = Duration::from_millis(200);
const FOLD_DURATION: Duration = Duration::from_millis(150);

pub trait Foldable: PartialEq {
    fn expansion(&self) -> Option<(&str, bool)>;
}

pub struct FoldingList<R> {
    rows: Vec<R>,
    row_height: f32,
    row_sizes: Rc<Vec<Size<Pixels>>>,
    fold: Option<Fold<R>>,
    scroll_handle: VirtualListScrollHandle,
}

impl<R: Foldable> FoldingList<R> {
    pub fn new(row_height: f32) -> Self {
        Self {
            rows: Vec::new(),
            row_height,
            row_sizes: Rc::default(),
            fold: None,
            scroll_handle: VirtualListScrollHandle::new(),
        }
    }

    pub fn scroll_handle(&self) -> &VirtualListScrollHandle {
        &self.scroll_handle
    }

    pub fn set_rows(&mut self, rows: Vec<R>) {
        self.row_sizes = Rc::new(vec![row_size(self.row_height); rows.len()]);
        self.rows = rows;
        self.fold = None;
    }

    pub fn toggle_rows(&mut self, key: &str, rows: Vec<R>, cx: &App) {
        let interrupted = self.fold.take();
        let previous = std::mem::take(&mut self.rows);
        self.set_rows(rows);
        if !cx.reduce_motion() {
            let now = cx.background_executor().now();
            let visible_rows = self.visible_rows();
            self.fold = Fold::new(key, previous, &self.rows, visible_rows, interrupted, now);
        }
    }

    pub fn advance(&mut self, window: &Window, cx: &App) {
        let Some(fold) = &mut self.fold else {
            return;
        };
        let now = cx.background_executor().now();
        if cx.reduce_motion() || fold.advance(now, &cx.theme().motion_tokens().easing_move) {
            self.fold = None;
        } else {
            window.request_animation_frame();
        }
    }

    pub fn openness_of(&self, key: &str, expanded: bool) -> f32 {
        match &self.fold {
            Some(fold) if fold.key() == key => fold.openness(),
            _ if expanded => 1.,
            _ => 0.,
        }
    }

    pub fn render_items(
        &self,
        range: Range<usize>,
        render_row: impl Fn(usize, &R) -> AnyElement,
    ) -> Vec<AnyElement> {
        range
            .filter_map(|item| match self.item(item) {
                FoldItem::Row(index) => Some(render_row(index, self.rows.get(index)?)),
                FoldItem::Fold => self.render_fold(&render_row),
            })
            .collect()
    }

    pub fn virtual_list<V: Render>(
        &self,
        view: Entity<V>,
        id: impl Into<ElementId>,
        render_items: impl Fn(&mut V, Range<usize>, &mut Window, &mut Context<V>) -> Vec<AnyElement>
        + 'static,
    ) -> VirtualList {
        let mut list = v_virtual_list(view, id, self.item_sizes(), render_items)
            .track_scroll(&self.scroll_handle)
            .size_full();
        list.style().restrict_scroll_to_axis = Some(false);
        list.overflow_x_hidden()
    }

    #[cfg(test)]
    pub fn rows(&self) -> &[R] {
        &self.rows
    }

    #[cfg(test)]
    pub fn openness(&self) -> Option<f32> {
        self.fold.as_ref().map(Fold::openness)
    }

    #[cfg(test)]
    pub fn item_count(&self) -> usize {
        self.item_sizes().len()
    }

    fn visible_rows(&self) -> f32 {
        let viewport = self.scroll_handle.bounds().size.height - self.scroll_handle.offset().y;
        f32::from(viewport) / self.row_height
    }

    fn item(&self, item: usize) -> FoldItem {
        self.fold
            .as_ref()
            .map_or(FoldItem::Row(item), |fold| fold.item(item))
    }

    fn item_sizes(&self) -> Rc<Vec<Size<Pixels>>> {
        let Some(fold) = &self.fold else {
            return self.row_sizes.clone();
        };
        let mut sizes = vec![row_size(self.row_height); fold.item_count(self.rows.len())];
        sizes[fold.item_index()] = row_size(fold.height() * self.row_height);
        Rc::new(sizes)
    }

    fn render_fold(&self, render_row: &impl Fn(usize, &R) -> AnyElement) -> Option<AnyElement> {
        let fold = self.fold.as_ref()?;
        let block = div()
            .h(px(fold.height() * self.row_height))
            .overflow_hidden()
            .opacity(fold.openness());
        Some(match fold.block() {
            FoldBlock::Revealed(indices) => block
                .children(
                    indices.filter_map(|index| Some(render_row(index, self.rows.get(index)?))),
                )
                .into_any_element(),
            FoldBlock::Leaving(rows) => block
                .id("leaving-rows")
                .relative()
                .children(
                    rows.iter()
                        .enumerate()
                        .map(|(offset, row)| render_row(fold.item_index() + offset, row)),
                )
                .child(div().absolute().inset_0().block_mouse_except_scroll())
                .into_any_element(),
        })
    }
}

pub fn chevron(openness: f32, palette: &Palette) -> Icon {
    Icon::new(IconName::ChevronRight)
        .xsmall()
        .text_color(palette.text_muted)
        .rotate(radians(openness * FRAC_PI_2))
}

fn row_size(height: f32) -> Size<Pixels> {
    size(px(0.), px(height))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FoldItem {
    Row(usize),
    Fold,
}

#[derive(Debug, PartialEq)]
enum FoldBlock<'a, R> {
    Revealed(Range<usize>),
    Leaving(&'a [R]),
}

struct Fold<R> {
    key: String,
    header: usize,
    unfolding: bool,
    span: usize,
    leaving: Vec<R>,
    distance: f32,
    from: f32,
    openness: f32,
    started: Instant,
    duration: Duration,
}

impl<R: Foldable> Fold<R> {
    fn new(
        key: &str,
        previous: Vec<R>,
        rows: &[R],
        visible_rows: f32,
        interrupted: Option<Fold<R>>,
        now: Instant,
    ) -> Option<Self> {
        let header = rows
            .iter()
            .position(|row| row.expansion().is_some_and(|(row_key, _)| row_key == key))?;
        let (_, unfolding) = rows[header].expansion()?;
        if previous.get(header)?.expansion() != Some((key, !unfolding)) {
            return None;
        }
        let (longer, shorter) = if unfolding {
            (rows, previous.as_slice())
        } else {
            (previous.as_slice(), rows)
        };
        let span = longer.len().checked_sub(shorter.len())?;
        if !only_the_block_under_the_header_changes(longer, shorter, header, span) {
            return None;
        }
        let interrupted = interrupted.filter(|fold| fold.key == key && fold.span == span);
        let distance = interrupted.as_ref().map_or_else(
            || (visible_rows - (header + 1) as f32).clamp(0.0, span as f32),
            |fold| fold.distance,
        );
        let target = target_openness(unfolding);
        let from = interrupted.map_or(1.0 - target, |fold| fold.openness);
        let leaving = if unfolding {
            Vec::new()
        } else {
            previous
                .into_iter()
                .skip(header + 1)
                .take(rows_within(distance, span))
                .collect()
        };
        let duration = if unfolding {
            UNFOLD_DURATION
        } else {
            FOLD_DURATION
        };
        Some(Self {
            key: key.to_string(),
            header,
            unfolding,
            span,
            leaving,
            distance,
            from,
            openness: from,
            started: now,
            duration: duration.mul_f32((target - from).abs()),
        })
    }

    fn key(&self) -> &str {
        &self.key
    }

    fn openness(&self) -> f32 {
        self.openness
    }

    fn advance(&mut self, now: Instant, easing: &Easing) -> bool {
        let progress = if self.duration.is_zero() {
            1.0
        } else {
            now.saturating_duration_since(self.started).as_secs_f32() / self.duration.as_secs_f32()
        };
        self.openness =
            self.from + (target_openness(self.unfolding) - self.from) * easing.sample(progress);
        progress >= 1.0
    }

    fn item_count(&self, rows: usize) -> usize {
        rows + 1 - self.rows_inside()
    }

    fn item_index(&self) -> usize {
        self.header + 1
    }

    fn item(&self, index: usize) -> FoldItem {
        match index.cmp(&self.item_index()) {
            Ordering::Less => FoldItem::Row(index),
            Ordering::Equal => FoldItem::Fold,
            Ordering::Greater => FoldItem::Row(index - 1 + self.rows_inside()),
        }
    }

    fn height(&self) -> f32 {
        self.openness * self.distance
    }

    fn block(&self) -> FoldBlock<'_, R> {
        let shown = rows_within(self.height(), self.span);
        if self.unfolding {
            FoldBlock::Revealed(self.item_index()..self.item_index() + shown)
        } else {
            FoldBlock::Leaving(&self.leaving[..shown.min(self.leaving.len())])
        }
    }

    fn rows_inside(&self) -> usize {
        if self.unfolding { self.span } else { 0 }
    }
}

fn target_openness(unfolding: bool) -> f32 {
    if unfolding { 1.0 } else { 0.0 }
}

fn only_the_block_under_the_header_changes<R: PartialEq>(
    longer: &[R],
    shorter: &[R],
    header: usize,
    span: usize,
) -> bool {
    longer[..header] == shorter[..header] && longer[header + 1 + span..] == shorter[header + 1..]
}

fn rows_within(height: f32, span: usize) -> usize {
    (height.ceil() as usize).min(span)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::git::{Branch, ChangeKind, FileChange, References, Tag};
    use crate::ui::repository::file_rows::{FileListMode, FileRow, build_file_rows};
    use crate::ui::repository::sidebar_rows::{
        Section, SidebarIndex, SidebarReference, SidebarRow, SidebarSource,
    };

    fn section(section: Section, expanded: bool) -> SidebarRow {
        SidebarRow::Section {
            section,
            shown: 0,
            total: 0,
            expanded,
        }
    }

    fn tag(name: &str) -> SidebarRow {
        SidebarRow::Reference {
            reference: SidebarReference::Tag(Tag {
                name: name.to_string(),
                target: format!("{name}-id"),
                annotated: false,
            }),
            label: name.to_string(),
            depth: 0,
        }
    }

    fn sidebar(tags_expanded: bool, tags: usize) -> Vec<SidebarRow> {
        let mut rows = vec![
            section(Section::Local, true),
            tag("main"),
            section(Section::Tags, tags_expanded),
        ];
        if tags_expanded {
            rows.extend((0..tags).map(|index| tag(&format!("v{index}"))));
        }
        rows.push(section(Section::Submodules, true));
        rows
    }

    fn labels(block: FoldBlock<SidebarRow>) -> Vec<String> {
        let FoldBlock::Leaving(rows) = block else {
            panic!("expected leaving rows");
        };
        rows.iter()
            .map(|row| match row {
                SidebarRow::Reference { label, .. } => label.clone(),
                _ => panic!("expected a reference row"),
            })
            .collect()
    }

    fn after(now: Instant, milliseconds: u64) -> Instant {
        now + Duration::from_millis(milliseconds)
    }

    fn branch_rows(branches: &[&str], collapsed: &[&str]) -> Vec<SidebarRow> {
        let references = References {
            branches: branches
                .iter()
                .map(|name| Branch {
                    name: name.to_string(),
                    target: format!("{name}-id"),
                    upstream: None,
                    upstream_gone: false,
                    ahead: 0,
                    behind: 0,
                    is_head: false,
                })
                .collect(),
            remote_branches: Vec::new(),
            tags: Vec::new(),
            replacements: Vec::new(),
        };
        let source = SidebarSource {
            references: &references,
            remotes: &[],
            stashes: &[],
            submodules: &[],
        };
        let collapsed: HashSet<String> = collapsed.iter().map(|key| key.to_string()).collect();
        SidebarIndex::new(&source).rows("", &collapsed)
    }

    #[test]
    fn unfolding_lays_the_revealed_rows_out_as_one_growing_block() {
        let now = Instant::now();
        let mut fold = Fold::new(
            "tags",
            sidebar(false, 4),
            &sidebar(true, 4),
            100.0,
            None,
            now,
        )
        .unwrap();

        assert_eq!(fold.item_count(sidebar(true, 4).len()), 5);
        assert_eq!(
            (0..5).map(|index| fold.item(index)).collect::<Vec<_>>(),
            vec![
                FoldItem::Row(0),
                FoldItem::Row(1),
                FoldItem::Row(2),
                FoldItem::Fold,
                FoldItem::Row(7),
            ]
        );
        assert_eq!(fold.height(), 0.0);
        assert_eq!(fold.block(), FoldBlock::Revealed(3..3));

        assert!(!fold.advance(after(now, 100), &Easing::Linear));
        assert_eq!(fold.height(), 2.0);
        assert_eq!(fold.block(), FoldBlock::Revealed(3..5));

        assert!(fold.advance(after(now, 200), &Easing::Linear));
        assert_eq!(fold.height(), 4.0);
        assert_eq!(fold.block(), FoldBlock::Revealed(3..7));
    }

    #[test]
    fn folding_keeps_the_leaving_rows_until_it_ends_sooner_than_unfolding() {
        let now = Instant::now();
        let mut fold = Fold::new(
            "tags",
            sidebar(true, 4),
            &sidebar(false, 4),
            100.0,
            None,
            now,
        )
        .unwrap();

        assert_eq!(fold.item_count(sidebar(false, 4).len()), 5);
        assert_eq!(fold.item(3), FoldItem::Fold);
        assert_eq!(fold.item(4), FoldItem::Row(3));
        assert_eq!(fold.height(), 4.0);
        assert_eq!(labels(fold.block()), vec!["v0", "v1", "v2", "v3"]);

        assert!(!fold.advance(after(now, 75), &Easing::Linear));
        assert_eq!(fold.openness(), 0.5);
        assert_eq!(labels(fold.block()), vec!["v0", "v1"]);

        assert!(fold.advance(after(now, 150), &Easing::Linear));
        assert_eq!(fold.height(), 0.0);
        assert!(labels(fold.block()).is_empty());
    }

    #[test]
    fn the_rows_below_travel_no_further_than_the_bottom_of_the_list() {
        let now = Instant::now();
        let fold = Fold::new(
            "tags",
            sidebar(true, 40),
            &sidebar(false, 40),
            5.5,
            None,
            now,
        )
        .unwrap();

        assert_eq!(fold.height(), 2.5);
        assert_eq!(labels(fold.block()), vec!["v0", "v1", "v2"]);

        let mut below_the_list = Fold::new(
            "tags",
            sidebar(false, 40),
            &sidebar(true, 40),
            2.0,
            None,
            now,
        )
        .unwrap();
        assert!(below_the_list.advance(after(now, 200), &Easing::Linear));
        assert_eq!(below_the_list.height(), 0.0);
        assert_eq!(below_the_list.block(), FoldBlock::Revealed(3..3));
    }

    #[test]
    fn a_fold_turned_back_midway_starts_from_where_the_rows_are() {
        let now = Instant::now();
        let mut unfolding = Fold::new(
            "tags",
            sidebar(false, 4),
            &sidebar(true, 4),
            100.0,
            None,
            now,
        )
        .unwrap();
        unfolding.advance(after(now, 50), &Easing::Linear);
        let turned = after(now, 50);

        let mut folding = Fold::new(
            "tags",
            sidebar(true, 4),
            &sidebar(false, 4),
            0.0,
            Some(unfolding),
            turned,
        )
        .unwrap();

        assert_eq!(folding.openness(), 0.25);
        assert_eq!(folding.height(), 1.0);
        assert!(!folding.advance(after(turned, 30), &Easing::Linear));
        assert!(folding.advance(after(turned, 38), &Easing::Linear));
        assert_eq!(folding.height(), 0.0);
    }

    #[test]
    fn nothing_folds_when_the_rows_under_the_header_stay() {
        let now = Instant::now();

        assert!(
            Fold::new(
                "tags",
                sidebar(true, 4),
                &sidebar(true, 4),
                100.0,
                None,
                now
            )
            .is_none()
        );
        assert!(
            Fold::new(
                "stashes",
                sidebar(true, 4),
                &sidebar(false, 4),
                100.0,
                None,
                now
            )
            .is_none()
        );
    }

    #[test]
    fn a_folder_whose_rows_are_split_by_a_folder_named_alike_folds_at_once() {
        let now = Instant::now();
        let branches = ["Feature/alpha", "feature/blob-10", "Feature/zeta"];
        let unfolded = branch_rows(&branches, &[]);
        let folded = branch_rows(&branches, &["local/Feature"]);

        assert_eq!(folded.len() + 2, unfolded.len());
        assert!(Fold::new("local/Feature", unfolded.clone(), &folded, 100.0, None, now).is_none());
        assert!(Fold::new("local/Feature", folded, &unfolded, 100.0, None, now).is_none());

        let mut folding_the_lowercase_folder = Fold::new(
            "local/feature",
            unfolded,
            &branch_rows(&branches, &["local/feature"]),
            100.0,
            None,
            now,
        )
        .unwrap();
        assert_eq!(
            labels(folding_the_lowercase_folder.block()),
            vec!["blob-10"]
        );
        assert!(folding_the_lowercase_folder.advance(after(now, 150), &Easing::Linear));
    }

    const CHANGED: [&str; 5] = [
        "README.md",
        "docs/guide.md",
        "src/main.rs",
        "src/ui/app.rs",
        "src/ui/menu.rs",
    ];

    fn file_tree(paths: &[&str], mode: FileListMode, collapsed: &[&str]) -> Vec<FileRow> {
        let changes: Vec<FileChange> = paths
            .iter()
            .map(|path| FileChange {
                path: path.to_string(),
                old_path: None,
                kind: ChangeKind::Modified,
            })
            .collect();
        let collapsed: HashSet<String> = collapsed.iter().map(|path| path.to_string()).collect();
        build_file_rows(&changes, mode, &collapsed)
    }

    fn tree(collapsed: &[&str]) -> Vec<FileRow> {
        file_tree(&CHANGED, FileListMode::Tree, collapsed)
    }

    fn names(block: FoldBlock<FileRow>) -> Vec<String> {
        let FoldBlock::Leaving(rows) = block else {
            panic!("expected leaving rows");
        };
        rows.iter()
            .map(|row| match row {
                FileRow::Folder { label, .. } => format!("{label}/"),
                FileRow::File { change, .. } => change.file_name().to_string(),
            })
            .collect()
    }

    #[test]
    fn a_file_tree_folder_folds_its_nested_rows_like_a_sidebar_section() {
        let now = Instant::now();
        let mut fold = Fold::new("src/", tree(&[]), &tree(&["src/"]), 100.0, None, now).unwrap();

        assert_eq!(fold.item_count(tree(&["src/"]).len()), 5);
        assert_eq!(
            (0..5).map(|index| fold.item(index)).collect::<Vec<_>>(),
            vec![
                FoldItem::Row(0),
                FoldItem::Row(1),
                FoldItem::Row(2),
                FoldItem::Fold,
                FoldItem::Row(3),
            ]
        );
        assert_eq!(
            names(fold.block()),
            vec!["ui/", "app.rs", "menu.rs", "main.rs"]
        );

        assert!(!fold.advance(after(now, 75), &Easing::Linear));
        assert_eq!(fold.openness(), 0.5);
        assert_eq!(names(fold.block()), vec!["ui/", "app.rs"]);

        assert!(fold.advance(after(now, 150), &Easing::Linear));
        assert!(names(fold.block()).is_empty());
    }

    #[test]
    fn a_nested_file_tree_folder_unfolds_between_the_rows_around_it() {
        let now = Instant::now();
        let mut fold =
            Fold::new("src/ui/", tree(&["src/ui/"]), &tree(&[]), 100.0, None, now).unwrap();

        assert_eq!(fold.item_count(tree(&[]).len()), 7);
        assert_eq!(fold.item(3), FoldItem::Row(3));
        assert_eq!(fold.item(4), FoldItem::Fold);
        assert_eq!(fold.item(5), FoldItem::Row(6));
        assert_eq!(fold.block(), FoldBlock::Revealed(4..4));

        assert!(!fold.advance(after(now, 100), &Easing::Linear));
        assert_eq!(fold.block(), FoldBlock::Revealed(4..5));

        assert!(fold.advance(after(now, 200), &Easing::Linear));
        assert_eq!(fold.block(), FoldBlock::Revealed(4..6));
    }

    #[test]
    fn a_file_tree_changed_elsewhere_or_listed_by_path_folds_at_once() {
        let now = Instant::now();
        let without_the_guide = file_tree(
            &[
                "README.md",
                "src/main.rs",
                "src/ui/app.rs",
                "src/ui/menu.rs",
            ],
            FileListMode::Tree,
            &["src/"],
        );
        let by_path = file_tree(&CHANGED, FileListMode::Path, &[]);

        assert!(Fold::new("src/", tree(&[]), &without_the_guide, 100.0, None, now).is_none());
        assert!(Fold::new("src/", by_path.clone(), &by_path, 100.0, None, now).is_none());
    }
}
