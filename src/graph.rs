#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GraphRow {
    pub lane: usize,
    pub passing: Vec<usize>,
    pub incoming: Vec<usize>,
    pub outgoing: Vec<usize>,
}

impl GraphRow {
    pub fn widest_lane(&self) -> usize {
        self.passing
            .iter()
            .chain(&self.incoming)
            .chain(&self.outgoing)
            .copied()
            .fold(self.lane, usize::max)
    }
}

pub struct GraphNode<'a> {
    pub id: &'a str,
    pub parents: &'a [String],
}

pub fn layout(nodes: &[GraphNode]) -> Vec<GraphRow> {
    let mut lanes: Vec<Option<&str>> = Vec::new();
    let mut rows = Vec::with_capacity(nodes.len());

    for node in nodes {
        let incoming: Vec<usize> = lanes
            .iter()
            .enumerate()
            .filter(|(_, expected)| **expected == Some(node.id))
            .map(|(lane, _)| lane)
            .collect();
        let lane = match incoming.first() {
            Some(lane) => *lane,
            None => free_lane(&mut lanes),
        };
        for incoming_lane in &incoming {
            lanes[*incoming_lane] = None;
        }
        let passing: Vec<usize> = lanes
            .iter()
            .enumerate()
            .filter(|(_, expected)| expected.is_some())
            .map(|(lane, _)| lane)
            .collect();

        let mut outgoing = Vec::with_capacity(node.parents.len());
        for (position, parent) in node.parents.iter().enumerate() {
            let expected = Some(parent.as_str());
            let target = if position == 0 {
                lane
            } else {
                lanes
                    .iter()
                    .position(|lane| *lane == expected)
                    .unwrap_or_else(|| free_lane(&mut lanes))
            };
            lanes[target] = expected;
            if !outgoing.contains(&target) {
                outgoing.push(target);
            }
        }

        while lanes.last() == Some(&None) {
            lanes.pop();
        }
        rows.push(GraphRow {
            lane,
            passing,
            incoming,
            outgoing,
        });
    }
    rows
}

fn free_lane(lanes: &mut Vec<Option<&str>>) -> usize {
    match lanes.iter().position(Option::is_none) {
        Some(lane) => lane,
        None => {
            lanes.push(None);
            lanes.len() - 1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(history: &[(&str, &[&str])]) -> Vec<GraphRow> {
        let parents: Vec<Vec<String>> = history
            .iter()
            .map(|(_, parents)| parents.iter().map(|parent| parent.to_string()).collect())
            .collect();
        let nodes: Vec<GraphNode> = history
            .iter()
            .zip(&parents)
            .map(|((id, _), parents)| GraphNode { id, parents })
            .collect();
        layout(&nodes)
    }

    #[test]
    fn keeps_a_linear_history_in_one_lane() {
        let rows = rows(&[("c", &["b"]), ("b", &["a"]), ("a", &[])]);

        assert!(rows.iter().all(|row| row.lane == 0));
        assert_eq!(rows[0].incoming, Vec::<usize>::new());
        assert_eq!(rows[0].outgoing, vec![0]);
        assert_eq!(rows[1].incoming, vec![0]);
        assert_eq!(rows[2].outgoing, Vec::<usize>::new());
        assert!(rows.iter().all(|row| row.passing.is_empty()));
    }

    #[test]
    fn puts_a_second_branch_in_its_own_lane() {
        let rows = rows(&[("main2", &["base"]), ("feature1", &["base"]), ("base", &[])]);

        assert_eq!(rows[0].lane, 0);
        assert_eq!(rows[1].lane, 1);
        assert_eq!(rows[1].passing, vec![0]);
        assert_eq!(rows[1].outgoing, vec![1]);
        assert_eq!(rows[2].lane, 0);
        assert_eq!(rows[2].incoming, vec![0, 1]);
    }

    #[test]
    fn opens_a_lane_for_the_second_parent_of_a_merge() {
        let rows = rows(&[
            ("merge", &["main1", "feature1"]),
            ("feature1", &["base"]),
            ("main1", &["base"]),
            ("base", &[]),
        ]);

        assert_eq!(rows[0].lane, 0);
        assert_eq!(rows[0].outgoing, vec![0, 1]);
        assert_eq!(rows[1].lane, 1);
        assert_eq!(rows[1].incoming, vec![1]);
        assert_eq!(rows[1].passing, vec![0]);
        assert_eq!(rows[1].outgoing, vec![1]);
        assert_eq!(rows[2].lane, 0);
        assert_eq!(rows[2].passing, vec![1]);
        assert_eq!(rows[3].lane, 0);
        assert_eq!(rows[3].incoming, vec![0, 1]);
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

        assert_eq!(rows[3].lane, 1);
        assert_eq!(rows[3].passing, vec![0]);
        assert_eq!(rows[4].incoming, vec![0, 1]);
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

        assert_eq!(rows[1].lane, 1);
        assert_eq!(rows[1].outgoing, vec![1, 0]);
        assert_eq!(rows[2].incoming, vec![0]);
        assert_eq!(rows[4].lane, 0);
        assert_eq!(rows[4].incoming, vec![0, 1]);
    }

    #[test]
    fn continues_lanes_for_commits_that_are_not_loaded() {
        let rows = rows(&[("tip", &["missing"]), ("other", &["also-missing"])]);

        assert_eq!(rows[1].lane, 1);
        assert_eq!(rows[1].passing, vec![0]);
        assert_eq!(rows[1].outgoing, vec![1]);
    }
}
