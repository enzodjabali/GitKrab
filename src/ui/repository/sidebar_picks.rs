use std::collections::HashSet;

#[derive(Default)]
pub struct Picks {
    keys: Vec<String>,
    anchor: Option<String>,
}

impl Picks {
    pub fn pick_only(&mut self, key: &str) {
        self.keys = vec![key.to_string()];
        self.anchor = Some(key.to_string());
    }

    pub fn toggle(&mut self, key: &str) {
        match self.keys.iter().position(|picked| picked == key) {
            Some(position) => {
                self.keys.remove(position);
            }
            None => self.keys.push(key.to_string()),
        }
        self.anchor = Some(key.to_string());
    }

    pub fn extend_to(&mut self, key: &str, listed: &[String]) {
        let anchor = self
            .anchor
            .as_deref()
            .and_then(|anchor| listed.iter().position(|listed| listed == anchor));
        let target = listed.iter().position(|listed| listed == key);
        let (Some(anchor), Some(target)) = (anchor, target) else {
            self.pick_only(key);
            return;
        };
        let range = anchor.min(target)..=anchor.max(target);
        self.keys = listed[range].to_vec();
    }

    pub fn keep_only(&mut self, existing: &HashSet<String>) {
        self.keys.retain(|key| existing.contains(key));
        if self
            .anchor
            .as_ref()
            .is_some_and(|anchor| !existing.contains(anchor))
        {
            self.anchor = None;
        }
    }

    pub fn clear(&mut self) {
        self.keys.clear();
        self.anchor = None;
    }

    pub fn contains(&self, key: &str) -> bool {
        self.keys.iter().any(|picked| picked == key)
    }

    pub fn is_group(&self) -> bool {
        self.keys.len() > 1
    }

    pub fn keys(&self) -> &[String] {
        &self.keys
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed() -> Vec<String> {
        ["a", "b", "c", "d", "e"].map(String::from).to_vec()
    }

    #[test]
    fn toggles_keys_in_and_out() {
        let mut picks = Picks::default();
        picks.pick_only("b");
        picks.toggle("d");
        picks.toggle("a");
        assert_eq!(picks.keys(), ["b", "d", "a"]);
        assert!(picks.is_group());

        picks.toggle("d");
        assert_eq!(picks.keys(), ["b", "a"]);
        picks.pick_only("c");
        assert_eq!(picks.keys(), ["c"]);
        assert!(!picks.is_group());
    }

    #[test]
    fn extends_from_the_last_clicked_key_in_both_directions() {
        let mut picks = Picks::default();
        picks.pick_only("b");
        picks.extend_to("d", &listed());
        assert_eq!(picks.keys(), ["b", "c", "d"]);

        picks.extend_to("a", &listed());
        assert_eq!(picks.keys(), ["a", "b"]);

        picks.toggle("e");
        picks.extend_to("c", &listed());
        assert_eq!(picks.keys(), ["c", "d", "e"]);
    }

    #[test]
    fn extending_without_a_listed_anchor_picks_only_the_clicked_key() {
        let mut picks = Picks::default();
        picks.extend_to("c", &listed());
        assert_eq!(picks.keys(), ["c"]);

        picks.pick_only("gone");
        picks.extend_to("d", &listed());
        assert_eq!(picks.keys(), ["d"]);
    }

    #[test]
    fn forgets_keys_that_no_longer_exist() {
        let mut picks = Picks::default();
        picks.pick_only("a");
        picks.toggle("c");
        picks.toggle("e");
        let existing = HashSet::from(["a".to_string(), "c".to_string()]);

        picks.keep_only(&existing);
        assert_eq!(picks.keys(), ["a", "c"]);
        picks.extend_to("a", &listed());
        assert_eq!(picks.keys(), ["a"]);
    }
}
