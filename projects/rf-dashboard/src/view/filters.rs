//! Build the checkbox editor from decoded wire types and this browser's selection.

use std::collections::{BTreeMap, BTreeSet};

use super::signals::Signal;
use crate::evidence::{Evidence, TransmissionKind};

pub(super) struct Editor {
    pub(super) recent: Vec<Choice>,
    pub(super) other: BTreeMap<&'static str, Vec<Choice>>,
}

pub(super) struct Choice {
    pub(super) key: String,
    pub(super) label: String,
    pub(super) hidden: bool,
    pub(super) recent: usize,
}

impl Editor {
    pub(super) fn new(
        signals: &[Signal],
        evidence: &Evidence,
        hidden: &BTreeSet<TransmissionKind>,
    ) -> Self {
        let mut recent = BTreeMap::new();
        for row in evidence.recent.iter().flat_map(|report| &report.frames) {
            *recent.entry(row.kind).or_default() += 1;
        }
        let mut editor = Self {
            recent: Vec::new(),
            other: BTreeMap::new(),
        };
        for kind in TransmissionKind::all() {
            let checked = hidden.contains(&kind);
            let occurrences = recent.get(&kind).copied().unwrap_or(0);
            // Saved choices stay editable even after changing the receiver's scan plan.
            let choices = if checked || occurrences != 0 {
                &mut editor.recent
            } else if signals
                .iter()
                .any(|signal| signal.selected && signal.name == kind.protocol())
            {
                editor.other.entry(kind.protocol()).or_default()
            } else {
                continue;
            };
            choices.push(Choice {
                key: kind.key(),
                label: kind.label(),
                hidden: checked,
                recent: occurrences,
            });
        }
        editor
            .recent
            .sort_by_key(|choice| std::cmp::Reverse(choice.recent));
        editor
    }
}
