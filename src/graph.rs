use std::collections::HashSet;
use std::sync::Arc;

const MAINLINE_LANE: usize = 0;
const LANES_PER_WORD: usize = u32::BITS as usize;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GraphRow {
    lanes: Box<[u32]>,
    outgoing_start: u32,
    passing_start: u32,
}

impl Default for GraphRow {
    fn default() -> Self {
        Self::new(MAINLINE_LANE, &[], &[], &[])
    }
}

impl GraphRow {
    pub fn new(lane: usize, passing: &[usize], incoming: &[usize], outgoing: &[usize]) -> Self {
        let outgoing_start = 1 + incoming.len();
        let passing_start = outgoing_start + outgoing.len();
        let words = passing
            .iter()
            .max()
            .map_or(0, |widest| widest / LANES_PER_WORD + 1);
        let mut lanes: Vec<u32> = [lane]
            .iter()
            .chain(incoming)
            .chain(outgoing)
            .map(|lane| *lane as u32)
            .chain(std::iter::repeat_n(0, words))
            .collect();
        for lane in passing {
            lanes[passing_start + lane / LANES_PER_WORD] |= 1 << (lane % LANES_PER_WORD);
        }
        Self {
            lanes: lanes.into_boxed_slice(),
            outgoing_start: outgoing_start as u32,
            passing_start: passing_start as u32,
        }
    }

    pub fn lane(&self) -> usize {
        self.lanes[0] as usize
    }

    pub fn passing(&self) -> impl Iterator<Item = usize> + Clone + '_ {
        self.lanes[self.passing_start as usize..]
            .iter()
            .enumerate()
            .flat_map(|(index, word)| {
                (0..LANES_PER_WORD)
                    .filter(move |bit| word & (1 << bit) != 0)
                    .map(move |bit| index * LANES_PER_WORD + bit)
            })
    }

    pub fn incoming(&self) -> impl Iterator<Item = usize> + Clone + '_ {
        widened(&self.lanes[1..self.outgoing_start as usize])
    }

    pub fn outgoing(&self) -> impl Iterator<Item = usize> + Clone + '_ {
        widened(&self.lanes[self.outgoing_start as usize..self.passing_start as usize])
    }

    pub fn widest_lane(&self) -> usize {
        widened(&self.lanes[..self.passing_start as usize])
            .chain(self.passing().last())
            .max()
            .unwrap_or(MAINLINE_LANE)
    }
}

fn widened(lanes: &[u32]) -> impl Iterator<Item = usize> + Clone + '_ {
    lanes.iter().map(|lane| *lane as usize)
}

pub struct GraphNode<'a> {
    pub id: &'a str,
    pub parents: &'a [Arc<str>],
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LaneState {
    mainline_start: Option<String>,
    mainline: Option<String>,
    slots: Vec<Option<Claim<String>>>,
}

pub fn layout<'a>(nodes: &[GraphNode<'a>], head: Option<&'a str>) -> (Vec<GraphRow>, LaneState) {
    let start = mainline_start(nodes, head);
    let lanes = Lanes {
        slots: Vec::new(),
        mainline: start,
    };
    lanes.place_all(nodes, start)
}

pub fn continue_layout<'a>(
    state: &'a LaneState,
    nodes: &[GraphNode<'a>],
    placed: usize,
    head: Option<&'a str>,
) -> Option<(Vec<GraphRow>, LaneState)> {
    let start = mainline_start(nodes, head);
    if start != state.mainline_start.as_deref() {
        return None;
    }
    let lanes = Lanes {
        slots: state
            .slots
            .iter()
            .map(|slot| slot.as_ref().map(Claim::borrowed))
            .collect(),
        mainline: state.mainline.as_deref(),
    };
    Some(lanes.place_all(nodes.get(placed..)?, start))
}

fn mainline_start<'a>(nodes: &[GraphNode<'a>], head: Option<&'a str>) -> Option<&'a str> {
    head.map(|head| mainline_tip(nodes, head).unwrap_or(head))
}

fn mainline_tip<'a>(nodes: &[GraphNode<'a>], head: &str) -> Option<&'a str> {
    let mut reaching_head = HashSet::from([head]);
    let mut tip = None;
    for node in nodes.iter().rev() {
        let reaches = node.id == head
            || node
                .parents
                .first()
                .is_some_and(|parent| reaching_head.contains(&**parent));
        if reaches {
            reaching_head.insert(node.id);
            tip = Some(node.id);
        }
    }
    tip
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Claim<Id> {
    id: Id,
    opened_by_merge: bool,
}

impl Claim<&str> {
    fn owned(self) -> Claim<String> {
        Claim {
            id: self.id.to_string(),
            opened_by_merge: self.opened_by_merge,
        }
    }
}

impl Claim<String> {
    fn borrowed(&self) -> Claim<&str> {
        Claim {
            id: &self.id,
            opened_by_merge: self.opened_by_merge,
        }
    }
}

struct Lanes<'a> {
    slots: Vec<Option<Claim<&'a str>>>,
    mainline: Option<&'a str>,
}

impl<'a> Lanes<'a> {
    fn place_all(
        mut self,
        nodes: &[GraphNode<'a>],
        start: Option<&str>,
    ) -> (Vec<GraphRow>, LaneState) {
        let rows = nodes.iter().map(|node| self.place(node)).collect();
        let state = LaneState {
            mainline_start: start.map(str::to_string),
            mainline: self.mainline.map(str::to_string),
            slots: self
                .slots
                .iter()
                .map(|slot| slot.map(Claim::owned))
                .collect(),
        };
        (rows, state)
    }

    fn place(&mut self, node: &GraphNode<'a>) -> GraphRow {
        let on_mainline = self.mainline == Some(node.id);
        let incoming = self.lanes_waiting_for(node.id);
        let lane = if on_mainline {
            MAINLINE_LANE
        } else {
            self.settled_lane(node.id)
                .unwrap_or_else(|| self.free_lane())
        };
        for waiting in &incoming {
            self.slots[*waiting] = None;
        }
        if self.slots.len() <= lane {
            self.slots.resize(lane + 1, None);
        }
        let passing: Vec<usize> = self
            .slots
            .iter()
            .enumerate()
            .filter(|(_, slot)| slot.is_some())
            .map(|(lane, _)| lane)
            .collect();
        if on_mainline {
            self.mainline = node.parents.first().map(|parent| &**parent);
        }

        let mut outgoing = Vec::with_capacity(node.parents.len());
        for (position, parent) in node.parents.iter().map(|parent| &**parent).enumerate() {
            let target = if position == 0 {
                lane
            } else {
                self.settled_lane(parent)
                    .unwrap_or_else(|| self.free_lane())
            };
            if !self.waits(target, parent) {
                self.slots[target] = Some(Claim {
                    id: parent,
                    opened_by_merge: position > 0,
                });
            }
            if !outgoing.contains(&target) {
                outgoing.push(target);
            }
        }

        while self.slots.last() == Some(&None) {
            self.slots.pop();
        }
        GraphRow::new(lane, &passing, &incoming, &outgoing)
    }

    fn waits(&self, lane: usize, id: &str) -> bool {
        matches!(self.slots.get(lane), Some(Some(claim)) if claim.id == id)
    }

    fn lanes_waiting_for(&self, id: &str) -> Vec<usize> {
        (0..self.slots.len())
            .filter(|lane| self.waits(*lane, id))
            .collect()
    }

    fn settled_lane(&self, id: &str) -> Option<usize> {
        if self.mainline == Some(id) {
            return Some(MAINLINE_LANE);
        }
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(lane, slot)| {
                slot.filter(|claim| claim.id == id)
                    .map(|claim| (!claim.opened_by_merge, lane))
            })
            .min()
            .map(|(_, lane)| lane)
    }

    fn free_lane(&mut self) -> usize {
        let first = usize::from(self.mainline.is_some());
        let lane = self
            .slots
            .iter()
            .skip(first)
            .position(Option::is_none)
            .map_or(self.slots.len().max(first), |offset| first + offset);
        if self.slots.len() <= lane {
            self.slots.resize(lane + 1, None);
        }
        lane
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_nodes<T>(history: &[(&str, &[&str])], use_nodes: impl FnOnce(&[GraphNode]) -> T) -> T {
        let parents: Vec<Vec<Arc<str>>> = history
            .iter()
            .map(|(_, parents)| parents.iter().map(|parent| Arc::from(*parent)).collect())
            .collect();
        let nodes: Vec<GraphNode> = history
            .iter()
            .zip(&parents)
            .map(|((id, _), parents)| GraphNode { id, parents })
            .collect();
        use_nodes(&nodes)
    }

    fn rows_from(history: &[(&str, &[&str])], head: Option<&str>) -> Vec<GraphRow> {
        with_nodes(history, |nodes| layout(nodes, head).0)
    }

    fn rows(history: &[(&str, &[&str])]) -> Vec<GraphRow> {
        rows_from(history, None)
    }

    fn lanes(rows: &[GraphRow]) -> Vec<usize> {
        rows.iter().map(GraphRow::lane).collect()
    }

    fn passing(row: &GraphRow) -> Vec<usize> {
        row.passing().collect()
    }

    fn incoming(row: &GraphRow) -> Vec<usize> {
        row.incoming().collect()
    }

    fn outgoing(row: &GraphRow) -> Vec<usize> {
        row.outgoing().collect()
    }

    fn assert_continues_like_a_full_layout(history: &[(&str, &[&str])], head: Option<&str>) {
        with_nodes(history, |nodes| {
            let (full, full_state) = layout(nodes, head);
            for placed in 0..=nodes.len() {
                let (first, state) = layout(&nodes[..placed], head);
                let same_start =
                    mainline_start(&nodes[..placed], head) == mainline_start(nodes, head);
                match continue_layout(&state, nodes, placed, head) {
                    Some((rest, rest_state)) => {
                        assert!(same_start);
                        assert_eq!([first, rest].concat(), full, "{placed}");
                        assert_eq!(rest_state, full_state, "{placed}");
                    }
                    None => assert!(!same_start, "{placed}"),
                }
            }
        });
    }

    #[test]
    fn continues_a_layout_from_the_lanes_left_by_the_rows_already_placed() {
        let octopus: &[(&str, &[&str])] = &[
            ("topic3", &["octopus"]),
            ("octopus", &["main2", "first", "second"]),
            ("second", &["base"]),
            ("main2", &["merge"]),
            ("first", &["base"]),
            ("merge", &["main1", "feature"]),
            ("feature", &["base"]),
            ("main1", &["base"]),
            ("base", &["root"]),
            ("orphan", &[]),
            ("root", &[]),
        ];
        for head in [
            None,
            Some("octopus"),
            Some("main1"),
            Some("first"),
            Some("absent"),
        ] {
            assert_continues_like_a_full_layout(octopus, head);
        }
        assert_continues_like_a_full_layout(
            &[
                ("develop4", &["develop3"]),
                ("main2", &["main1", "develop3"]),
                ("develop3", &["develop2"]),
                ("develop2", &["develop1", "main1"]),
                ("main1", &["base", "develop1"]),
                ("develop1", &["base"]),
                ("base", &[]),
            ],
            Some("main2"),
        );
    }

    #[test]
    fn keeps_the_lanes_of_a_row_in_one_compact_allocation() {
        let row = GraphRow::new(2, &[0, 1, 4], &[2, 3], &[2, 5]);
        let wide = GraphRow::new(40, &[1, 31, 32, 70], &[40], &[40, 3]);

        assert_eq!(row.lane(), 2);
        assert_eq!(passing(&row), vec![0, 1, 4]);
        assert_eq!(incoming(&row), vec![2, 3]);
        assert_eq!(outgoing(&row), vec![2, 5]);
        assert_eq!(row.widest_lane(), 5);
        assert_eq!(passing(&wide), vec![1, 31, 32, 70]);
        assert_eq!(incoming(&wide), vec![40]);
        assert_eq!(outgoing(&wide), vec![40, 3]);
        assert_eq!(wide.widest_lane(), 70);
        assert_eq!(GraphRow::default().lane(), 0);
        assert_eq!(GraphRow::default().widest_lane(), 0);
        assert!(passing(&GraphRow::default()).is_empty());
        assert!(size_of::<GraphRow>() <= 24);
    }

    #[test]
    fn keeps_a_linear_history_in_one_lane() {
        let rows = rows(&[("c", &["b"]), ("b", &["a"]), ("a", &[])]);

        assert!(rows.iter().all(|row| row.lane() == 0));
        assert_eq!(incoming(&rows[0]), Vec::<usize>::new());
        assert_eq!(outgoing(&rows[0]), vec![0]);
        assert_eq!(incoming(&rows[1]), vec![0]);
        assert_eq!(outgoing(&rows[2]), Vec::<usize>::new());
        assert!(rows.iter().all(|row| row.passing().next().is_none()));
    }

    #[test]
    fn puts_a_second_branch_in_its_own_lane() {
        let rows = rows(&[("main2", &["base"]), ("feature1", &["base"]), ("base", &[])]);

        assert_eq!(rows[0].lane(), 0);
        assert_eq!(rows[1].lane(), 1);
        assert_eq!(passing(&rows[1]), vec![0]);
        assert_eq!(outgoing(&rows[1]), vec![1]);
        assert_eq!(rows[2].lane(), 0);
        assert_eq!(incoming(&rows[2]), vec![0, 1]);
    }

    #[test]
    fn opens_a_lane_for_the_second_parent_of_a_merge() {
        let rows = rows(&[
            ("merge", &["main1", "feature1"]),
            ("feature1", &["base"]),
            ("main1", &["base"]),
            ("base", &[]),
        ]);

        assert_eq!(rows[0].lane(), 0);
        assert_eq!(outgoing(&rows[0]), vec![0, 1]);
        assert_eq!(rows[1].lane(), 1);
        assert_eq!(incoming(&rows[1]), vec![1]);
        assert_eq!(passing(&rows[1]), vec![0]);
        assert_eq!(outgoing(&rows[1]), vec![1]);
        assert_eq!(rows[2].lane(), 0);
        assert_eq!(passing(&rows[2]), vec![1]);
        assert_eq!(rows[3].lane(), 0);
        assert_eq!(incoming(&rows[3]), vec![0, 1]);
    }

    #[test]
    fn draws_a_merged_branch_from_its_merge_down_to_where_it_forked() {
        let rows = rows_from(
            &[
                ("merge", &["main2", "feature2"]),
                ("feature2", &["feature1"]),
                ("main2", &["main1"]),
                ("feature1", &["main1"]),
                ("main1", &[]),
            ],
            Some("merge"),
        );

        assert_eq!(lanes(&rows), vec![0, 1, 0, 1, 0]);
        assert_eq!(outgoing(&rows[0]), vec![0, 1]);
        assert_eq!(passing(&rows[2]), vec![1]);
        assert_eq!(passing(&rows[3]), vec![0]);
        assert_eq!(incoming(&rows[4]), vec![0, 1]);
    }

    #[test]
    fn keeps_each_stacked_branch_in_the_lane_its_merge_opened() {
        let rows = rows_from(
            &[
                ("merge3", &["merge2", "fix3"]),
                ("merge2", &["merge1", "fix2"]),
                ("merge1", &["base", "fix1"]),
                ("fix3", &["fix2"]),
                ("fix2", &["fix1"]),
                ("fix1", &["base"]),
                ("base", &[]),
            ],
            Some("merge3"),
        );

        assert_eq!(lanes(&rows), vec![0, 0, 0, 1, 2, 3, 0]);
        assert_eq!(outgoing(&rows[0]), vec![0, 1]);
        assert_eq!(outgoing(&rows[1]), vec![0, 2]);
        assert_eq!(outgoing(&rows[2]), vec![0, 3]);
        assert_eq!(outgoing(&rows[3]), vec![1]);
        assert_eq!(incoming(&rows[4]), vec![1, 2]);
        assert_eq!(incoming(&rows[5]), vec![2, 3]);
        assert_eq!(incoming(&rows[6]), vec![0, 3]);
        assert!(rows.iter().all(|row| row.widest_lane() <= 3));
    }

    #[test]
    fn keeps_a_branch_merged_several_times_in_one_lane() {
        let rows = rows_from(
            &[
                ("merge2", &["main", "feature3"]),
                ("feature3", &["feature2"]),
                ("main", &["merge1"]),
                ("feature2", &["feature1"]),
                ("merge1", &["base", "feature1"]),
                ("feature1", &["base"]),
                ("base", &[]),
            ],
            Some("merge2"),
        );

        assert_eq!(lanes(&rows), vec![0, 1, 0, 1, 0, 1, 0]);
        assert_eq!(outgoing(&rows[4]), vec![0, 1]);
        assert_eq!(passing(&rows[4]), vec![1]);
        assert_eq!(incoming(&rows[6]), vec![0, 1]);
    }

    #[test]
    fn keeps_the_current_branch_in_the_first_lane_beside_a_newer_branch_never_merged() {
        let rows = rows_from(
            &[
                ("topic2", &["topic1"]),
                ("main2", &["main1"]),
                ("topic1", &["main1"]),
                ("main1", &[]),
            ],
            Some("main2"),
        );

        assert_eq!(lanes(&rows), vec![1, 0, 1, 0]);
        assert_eq!(passing(&rows[0]), Vec::<usize>::new());
        assert_eq!(incoming(&rows[1]), Vec::<usize>::new());
        assert_eq!(passing(&rows[1]), vec![1]);
        assert_eq!(incoming(&rows[3]), vec![0, 1]);
    }

    #[test]
    fn keeps_a_long_lived_branch_in_its_own_lane_next_to_the_main_line() {
        let rows = rows_from(
            &[
                ("develop4", &["develop3"]),
                ("main2", &["main1", "develop3"]),
                ("develop3", &["develop2"]),
                ("develop2", &["develop1", "main1"]),
                ("main1", &["base", "develop1"]),
                ("develop1", &["base"]),
                ("base", &[]),
            ],
            Some("main2"),
        );

        assert_eq!(lanes(&rows), vec![1, 0, 1, 1, 0, 1, 0]);
        assert_eq!(outgoing(&rows[1]), vec![0, 1]);
        assert_eq!(outgoing(&rows[3]), vec![1, 0]);
        assert_eq!(outgoing(&rows[4]), vec![0, 1]);
        assert!(rows.iter().all(|row| row.widest_lane() <= 1));
    }

    #[test]
    fn moves_the_current_branch_into_the_first_lane_where_another_branch_claimed_its_parent() {
        let rows = rows_from(
            &[("topic", &["main1"]), ("main2", &["main1"]), ("main1", &[])],
            Some("main2"),
        );

        assert_eq!(lanes(&rows), vec![1, 0, 0]);
        assert_eq!(outgoing(&rows[1]), vec![0]);
        assert_eq!(incoming(&rows[2]), vec![0, 1]);
    }

    #[test]
    fn follows_the_current_branch_up_to_its_newer_upstream_in_the_first_lane() {
        let rows = rows_from(
            &[
                ("upstream2", &["upstream1"]),
                ("upstream1", &["local"]),
                ("topic", &["base"]),
                ("local", &["base"]),
                ("base", &[]),
            ],
            Some("local"),
        );

        assert_eq!(lanes(&rows), vec![0, 0, 1, 0, 0]);
        assert_eq!(incoming(&rows[3]), vec![0]);
        assert_eq!(incoming(&rows[4]), vec![0, 1]);
    }

    #[test]
    fn merges_the_current_branch_through_the_first_lane_from_a_newer_merge() {
        let rows = rows_from(
            &[
                ("main", &["merge"]),
                ("merge", &["base", "feature2"]),
                ("feature2", &["feature1"]),
                ("feature1", &["base"]),
                ("base", &[]),
            ],
            Some("feature2"),
        );

        assert_eq!(lanes(&rows), vec![1, 1, 0, 0, 0]);
        assert_eq!(outgoing(&rows[1]), vec![1, 0]);
        assert_eq!(incoming(&rows[2]), vec![0]);
        assert_eq!(incoming(&rows[4]), vec![0, 1]);
        assert!(rows.iter().all(|row| row.widest_lane() <= 1));
    }

    #[test]
    fn opens_a_lane_for_each_extra_parent_of_an_octopus_merge() {
        let rows = rows_from(
            &[
                ("octopus", &["main1", "first", "second"]),
                ("second", &["base"]),
                ("first", &["base"]),
                ("main1", &["base"]),
                ("base", &[]),
            ],
            Some("octopus"),
        );

        assert_eq!(outgoing(&rows[0]), vec![0, 1, 2]);
        assert_eq!(lanes(&rows), vec![0, 2, 1, 0, 0]);
        assert_eq!(incoming(&rows[4]), vec![0, 1, 2]);
    }

    #[test]
    fn starts_unrelated_histories_in_free_lanes() {
        let rows = rows_from(
            &[
                ("main2", &["main1"]),
                ("pages2", &["pages1"]),
                ("main1", &[]),
                ("pages1", &[]),
                ("orphan", &[]),
            ],
            Some("main2"),
        );

        assert_eq!(lanes(&rows), vec![0, 1, 0, 1, 0]);
        assert_eq!(passing(&rows[3]), Vec::<usize>::new());
        assert_eq!(outgoing(&rows[3]), Vec::<usize>::new());
        assert_eq!(incoming(&rows[4]), Vec::<usize>::new());
    }

    #[test]
    fn reuses_lanes_that_were_released() {
        let rows = rows(&[
            ("tip1", &["base"]),
            ("tip2", &["base"]),
            ("base", &["root"]),
            ("tip3", &["root"]),
            ("root", &[]),
        ]);

        assert_eq!(rows[3].lane(), 1);
        assert_eq!(passing(&rows[3]), vec![0]);
        assert_eq!(incoming(&rows[4]), vec![0, 1]);
        assert_eq!(rows[3].widest_lane(), 1);
    }

    #[test]
    fn joins_a_merge_to_a_lane_that_already_waits_for_the_parent() {
        let rows = rows(&[
            ("other", &["feature1"]),
            ("merge", &["main1", "feature1"]),
            ("feature1", &["base"]),
            ("main1", &["base"]),
            ("base", &[]),
        ]);

        assert_eq!(rows[1].lane(), 1);
        assert_eq!(outgoing(&rows[1]), vec![1, 0]);
        assert_eq!(incoming(&rows[2]), vec![0]);
        assert_eq!(rows[4].lane(), 0);
        assert_eq!(incoming(&rows[4]), vec![0, 1]);
    }

    #[test]
    fn continues_lanes_for_commits_that_are_not_loaded() {
        let rows = rows_from(
            &[("tip", &["missing"]), ("other", &["also-missing"])],
            Some("tip"),
        );

        assert_eq!(rows[1].lane(), 1);
        assert_eq!(passing(&rows[1]), vec![0]);
        assert_eq!(outgoing(&rows[1]), vec![1]);
    }

    #[test]
    fn keeps_the_first_lane_free_for_a_current_commit_that_is_not_loaded() {
        let rows = rows_from(&[("tip", &["base"]), ("base", &[])], Some("absent"));

        assert_eq!(lanes(&rows), vec![1, 1]);
        assert_eq!(outgoing(&rows[0]), vec![1]);
    }

    #[test]
    fn draws_a_merged_line_on_the_first_lane_when_its_commit_is_not_loaded() {
        let rows = rows_from(
            &[("merge", &["main", "side"]), ("main", &["base"])],
            Some("side"),
        );

        assert_eq!(lanes(&rows), vec![1, 1]);
        assert_eq!(outgoing(&rows[0]), vec![1, 0]);
        assert_eq!(passing(&rows[1]), vec![0]);
    }
}
