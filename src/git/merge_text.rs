use std::ops::Range;

const MARKER_SIZE: usize = 7;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergeSide {
    Current,
    Incoming,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeConflict {
    pub current_label: String,
    pub incoming_label: String,
    pub current: Vec<String>,
    pub incoming: Vec<String>,
}

impl MergeConflict {
    pub fn lines(&self, side: MergeSide) -> &[String] {
        match side {
            MergeSide::Current => &self.current,
            MergeSide::Incoming => &self.incoming,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MergeSegment {
    Common(Vec<String>),
    Conflict(MergeConflict),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MergeChoice {
    current: Vec<bool>,
    incoming: Vec<bool>,
}

impl MergeChoice {
    fn none_of(conflict: &MergeConflict) -> Self {
        Self {
            current: vec![false; conflict.current.len()],
            incoming: vec![false; conflict.incoming.len()],
        }
    }

    fn lines_mut(&mut self, side: MergeSide) -> &mut Vec<bool> {
        match side {
            MergeSide::Current => &mut self.current,
            MergeSide::Incoming => &mut self.incoming,
        }
    }

    pub fn taken(&self, side: MergeSide) -> &[bool] {
        match side {
            MergeSide::Current => &self.current,
            MergeSide::Incoming => &self.incoming,
        }
    }

    pub fn takes_line(&self, side: MergeSide, line: usize) -> bool {
        self.taken(side).get(line).copied().unwrap_or(false)
    }

    pub fn takes_all(&self, side: MergeSide) -> bool {
        let taken = self.taken(side);
        !taken.is_empty() && taken.iter().all(|taken| *taken)
    }

    pub fn takes_some(&self, side: MergeSide) -> bool {
        self.taken(side).iter().any(|taken| *taken)
    }

    pub fn is_made(&self) -> bool {
        self.takes_some(MergeSide::Current) || self.takes_some(MergeSide::Incoming)
    }

    pub fn toggle_line(&mut self, side: MergeSide, line: usize) {
        if let Some(taken) = self.lines_mut(side).get_mut(line) {
            *taken = !*taken;
        }
    }

    pub fn set_side(&mut self, side: MergeSide, taken: bool) {
        self.lines_mut(side).fill(taken);
    }

    pub fn take_only(&mut self, side: MergeSide) {
        self.set_side(side, true);
        let other = match side {
            MergeSide::Current => MergeSide::Incoming,
            MergeSide::Incoming => MergeSide::Current,
        };
        self.set_side(other, false);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeOutput {
    pub text: String,
    pub conflict_lines: Vec<Range<usize>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeText {
    pub segments: Vec<MergeSegment>,
    newline: &'static str,
}

enum Marker {
    Start(String),
    Base,
    Separator,
    End(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Outside,
    Current,
    Base,
    Incoming,
}

impl MergeText {
    pub fn parse(text: &str) -> Option<Self> {
        let mut segments = Vec::new();
        let mut common: Vec<String> = Vec::new();
        let mut conflict: Option<MergeConflict> = None;
        let mut section = Section::Outside;
        for line in text.split_inclusive('\n') {
            let marker = marker(line);
            match (section, marker) {
                (Section::Outside, Some(Marker::Start(label))) => {
                    if !common.is_empty() {
                        segments.push(MergeSegment::Common(std::mem::take(&mut common)));
                    }
                    conflict = Some(MergeConflict {
                        current_label: label,
                        incoming_label: String::new(),
                        current: Vec::new(),
                        incoming: Vec::new(),
                    });
                    section = Section::Current;
                }
                (Section::Outside, _) => common.push(line.to_string()),
                (Section::Current, Some(Marker::Base)) => section = Section::Base,
                (Section::Current | Section::Base, Some(Marker::Separator)) => {
                    section = Section::Incoming
                }
                (Section::Current, None) => conflict.as_mut()?.current.push(line.to_string()),
                (Section::Base, None) => {}
                (Section::Incoming, Some(Marker::End(label))) => {
                    let mut finished = conflict.take()?;
                    finished.incoming_label = label;
                    segments.push(MergeSegment::Conflict(finished));
                    section = Section::Outside;
                }
                (Section::Incoming, None) => conflict.as_mut()?.incoming.push(line.to_string()),
                _ => return None,
            }
        }
        if section != Section::Outside {
            return None;
        }
        if !common.is_empty() {
            segments.push(MergeSegment::Common(common));
        }
        let merge = Self {
            segments,
            newline: if text.contains("\r\n") { "\r\n" } else { "\n" },
        };
        (merge.conflicts().count() > 0).then_some(merge)
    }

    pub fn conflicts(&self) -> impl Iterator<Item = &MergeConflict> {
        self.segments.iter().filter_map(|segment| match segment {
            MergeSegment::Conflict(conflict) => Some(conflict),
            MergeSegment::Common(_) => None,
        })
    }

    pub fn no_choices(&self) -> Vec<MergeChoice> {
        self.conflicts().map(MergeChoice::none_of).collect()
    }

    pub fn output(&self, choices: &[MergeChoice]) -> MergeOutput {
        let mut text = String::new();
        let mut line = 0;
        let mut conflict_lines = Vec::new();
        let mut choices = choices.iter();
        for segment in &self.segments {
            match segment {
                MergeSegment::Common(lines) => {
                    for common in lines {
                        self.push_line(&mut text, common);
                        line += 1;
                    }
                }
                MergeSegment::Conflict(conflict) => {
                    let start = line;
                    let choice = choices.next();
                    for side in [MergeSide::Current, MergeSide::Incoming] {
                        for (index, taken) in conflict.lines(side).iter().enumerate() {
                            if choice.is_some_and(|choice| choice.takes_line(side, index)) {
                                self.push_line(&mut text, taken);
                                line += 1;
                            }
                        }
                    }
                    conflict_lines.push(start..line);
                }
            }
        }
        MergeOutput {
            text,
            conflict_lines,
        }
    }

    fn push_line(&self, text: &mut String, line: &str) {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push_str(self.newline);
        }
        text.push_str(line);
    }
}

fn marker(line: &str) -> Option<Marker> {
    let content = line.trim_end_matches(['\n', '\r']);
    let label = |sign: char| -> Option<String> {
        let rest = content.strip_prefix(&sign.to_string().repeat(MARKER_SIZE))?;
        if rest.is_empty() {
            Some(String::new())
        } else {
            rest.strip_prefix(' ').map(|label| label.trim().to_string())
        }
    };
    if let Some(label) = label('<') {
        Some(Marker::Start(label))
    } else if let Some(label) = label('>') {
        Some(Marker::End(label))
    } else if label('|').is_some() {
        Some(Marker::Base)
    } else if content == "=".repeat(MARKER_SIZE) {
        Some(Marker::Separator)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TWO_CONFLICTS: &str = concat!(
        "fn main() {\n",
        "<<<<<<< HEAD\n",
        "    let name = \"everyone\";\n",
        "=======\n",
        "    let name = \"GitKrab\";\n",
        ">>>>>>> feature\n",
        "    println!(\"Hello\");\n",
        "}\n",
        "<<<<<<< HEAD\n",
        "fn a() {}\n",
        "=======\n",
        "fn b() {}\n",
        "fn c() {}\n",
        ">>>>>>> feature\n",
    );

    fn take(merge: &MergeText, sides: &[Option<MergeSide>]) -> String {
        let mut choices = merge.no_choices();
        for (choice, side) in choices.iter_mut().zip(sides) {
            if let Some(side) = side {
                choice.take_only(*side);
            }
        }
        merge.output(&choices).text
    }

    #[test]
    fn reads_each_conflict_with_its_labels_and_both_sides() {
        let merge = MergeText::parse(TWO_CONFLICTS).unwrap();
        let conflicts: Vec<&MergeConflict> = merge.conflicts().collect();
        assert_eq!(conflicts.len(), 2);
        assert_eq!(conflicts[0].current_label, "HEAD");
        assert_eq!(conflicts[0].incoming_label, "feature");
        assert_eq!(conflicts[0].current, ["    let name = \"everyone\";\n"]);
        assert_eq!(conflicts[1].incoming, ["fn b() {}\n", "fn c() {}\n"]);
    }

    #[test]
    fn builds_the_output_from_the_lines_taken_on_each_side() {
        let merge = MergeText::parse(TWO_CONFLICTS).unwrap();
        assert_eq!(
            take(
                &merge,
                &[Some(MergeSide::Current), Some(MergeSide::Incoming)]
            ),
            "fn main() {\n    let name = \"everyone\";\n    println!(\"Hello\");\n}\nfn b() {}\nfn c() {}\n"
        );

        let mut choices = merge.no_choices();
        choices[0].set_side(MergeSide::Current, true);
        choices[0].set_side(MergeSide::Incoming, true);
        choices[1].toggle_line(MergeSide::Incoming, 1);
        let output = merge.output(&choices);
        assert_eq!(
            output.text,
            "fn main() {\n    let name = \"everyone\";\n    let name = \"GitKrab\";\n    println!(\"Hello\");\n}\nfn c() {}\n"
        );
        assert_eq!(output.conflict_lines, [1..3, 5..6]);
    }

    #[test]
    fn leaves_a_conflict_empty_until_a_side_is_taken() {
        let merge = MergeText::parse(TWO_CONFLICTS).unwrap();
        let output = merge.output(&merge.no_choices());
        assert_eq!(output.text, "fn main() {\n    println!(\"Hello\");\n}\n");
        assert_eq!(output.conflict_lines, [1..1, 3..3]);
        assert!(merge.no_choices().iter().all(|choice| !choice.is_made()));
    }

    #[test]
    fn skips_the_common_ancestor_of_diff3_conflicts() {
        let text = "<<<<<<< ours\none\n||||||| base\nzero\n=======\ntwo\n>>>>>>> theirs\n";
        let merge = MergeText::parse(text).unwrap();
        assert_eq!(take(&merge, &[Some(MergeSide::Incoming)]), "two\n");
        assert_eq!(take(&merge, &[Some(MergeSide::Current)]), "one\n");
    }

    #[test]
    fn keeps_windows_line_endings_and_a_missing_final_newline() {
        let text = "a\r\n<<<<<<< HEAD\r\nb\r\n=======\r\nc\r\n>>>>>>> other\r\nd";
        let merge = MergeText::parse(text).unwrap();
        assert_eq!(take(&merge, &[Some(MergeSide::Incoming)]), "a\r\nc\r\nd");

        let text = "<<<<<<< HEAD\nlast\n=======\nfinal\n>>>>>>> other";
        let merge = MergeText::parse(text).unwrap();
        let mut choices = merge.no_choices();
        choices[0].set_side(MergeSide::Current, true);
        choices[0].set_side(MergeSide::Incoming, true);
        assert_eq!(merge.output(&choices).text, "last\nfinal\n");
    }

    #[test]
    fn treats_marker_lookalikes_outside_a_conflict_as_text() {
        let text =
            "Title\n=======\n<<<<<<<< not a marker\n<<<<<<< HEAD\nx\n=======\ny\n>>>>>>> b\n";
        let merge = MergeText::parse(text).unwrap();
        assert_eq!(
            take(&merge, &[Some(MergeSide::Current)]),
            "Title\n=======\n<<<<<<<< not a marker\nx\n"
        );
    }

    #[test]
    fn refuses_text_without_conflicts_or_with_broken_markers() {
        assert!(MergeText::parse("plain\ntext\n").is_none());
        assert!(MergeText::parse("<<<<<<< HEAD\nx\n=======\ny\n").is_none());
        assert!(
            MergeText::parse("<<<<<<< HEAD\nx\n<<<<<<< HEAD\n=======\ny\n>>>>>>> b\n").is_none()
        );
        assert!(MergeText::parse("<<<<<<< HEAD\nx\n>>>>>>> b\n").is_none());
        assert!(MergeText::parse("").is_none());
    }

    #[test]
    fn tells_whether_a_side_is_taken_fully_or_partly() {
        let merge = MergeText::parse(TWO_CONFLICTS).unwrap();
        let mut choice = merge.no_choices().remove(1);
        assert!(!choice.takes_some(MergeSide::Incoming));
        choice.toggle_line(MergeSide::Incoming, 0);
        assert!(choice.takes_some(MergeSide::Incoming));
        assert!(!choice.takes_all(MergeSide::Incoming));
        choice.toggle_line(MergeSide::Incoming, 1);
        assert!(choice.takes_all(MergeSide::Incoming));
        choice.take_only(MergeSide::Current);
        assert!(choice.takes_all(MergeSide::Current));
        assert!(!choice.takes_some(MergeSide::Incoming));
    }
}
