use std::cmp::Ordering;
use std::ops::Range;
use std::time::{Duration, Instant};

use gpui_kit::base::Easing;

use crate::ui::repository::sidebar_rows::SidebarRow;

const UNFOLD_DURATION: Duration = Duration::from_millis(200);
const FOLD_DURATION: Duration = Duration::from_millis(150);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SidebarItem {
    Row(usize),
    Fold,
}

#[derive(Debug, PartialEq)]
pub enum FoldBlock<'a> {
    Revealed(Range<usize>),
    Leaving(&'a [SidebarRow]),
}

pub struct Fold {
    key: String,
    header: usize,
    unfolding: bool,
    span: usize,
    leaving: Vec<SidebarRow>,
    distance: f32,
    from: f32,
    openness: f32,
    started: Instant,
    duration: Duration,
}

impl Fold {
    pub fn new(
        key: &str,
        previous: Vec<SidebarRow>,
        rows: &[SidebarRow],
        visible_rows: f32,
        interrupted: Option<Fold>,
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

    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn openness(&self) -> f32 {
        self.openness
    }

    pub fn advance(&mut self, now: Instant, easing: &Easing) -> bool {
        let progress = if self.duration.is_zero() {
            1.0
        } else {
            now.saturating_duration_since(self.started).as_secs_f32() / self.duration.as_secs_f32()
        };
        self.openness =
            self.from + (target_openness(self.unfolding) - self.from) * easing.sample(progress);
        progress >= 1.0
    }

    pub fn item_count(&self, rows: usize) -> usize {
        rows + 1 - self.rows_inside()
    }

    pub fn item_index(&self) -> usize {
        self.header + 1
    }

    pub fn item(&self, index: usize) -> SidebarItem {
        match index.cmp(&self.item_index()) {
            Ordering::Less => SidebarItem::Row(index),
            Ordering::Equal => SidebarItem::Fold,
            Ordering::Greater => SidebarItem::Row(index - 1 + self.rows_inside()),
        }
    }

    pub fn height(&self) -> f32 {
        self.openness * self.distance
    }

    pub fn block(&self) -> FoldBlock<'_> {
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

fn only_the_block_under_the_header_changes(
    longer: &[SidebarRow],
    shorter: &[SidebarRow],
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
    use crate::git::{Branch, References, Tag};
    use crate::ui::repository::sidebar_rows::{
        Section, SidebarIndex, SidebarReference, SidebarSource,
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

    fn labels(block: FoldBlock) -> Vec<String> {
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
                SidebarItem::Row(0),
                SidebarItem::Row(1),
                SidebarItem::Row(2),
                SidebarItem::Fold,
                SidebarItem::Row(7),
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
        assert_eq!(fold.item(3), SidebarItem::Fold);
        assert_eq!(fold.item(4), SidebarItem::Row(3));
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
}
