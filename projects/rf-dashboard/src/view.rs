//! Escaped server-rendered views for receiver controls and retained observations.

mod filters;
pub(crate) mod signals;
#[cfg(test)]
mod tests;

use std::{collections::BTreeSet, time::SystemTime};

use askama::Template;
use serde::Deserialize;

use crate::engine::{Phase, Session};
use crate::evidence::{Counts, Evidence, Frame, TransmissionKind};
use crate::progress::Receiver;
use crate::scan::ScanPlan;
use signals::Signal;

pub(crate) const CSS: &str = include_str!("assets/console.css");
const FRAMES_PER_PAGE: usize = 24;

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct FeedOptions {
    page: u16,
    pause: bool,
    signal: Option<String>,
    edit_types: bool,
    /// Loaded from this browser's preference cookie on every snapshot.
    #[serde(skip)]
    pub(crate) hidden: BTreeSet<TransmissionKind>,
}

impl FeedOptions {
    fn filter<'a>(&self, signals: &'a [Signal]) -> Option<&'a Signal> {
        signals
            .iter()
            .find(|signal| signal.selected && Some(signal.field) == self.signal.as_deref())
    }

    pub(crate) fn inspector_url(&self, plan: ScanPlan) -> String {
        let field = self
            .filter(&signals::options(plan))
            .map_or("all", |signal| signal.field);
        format!(
            "/?signal={field}&page={}&pause={}#packets",
            self.page.max(1),
            self.pause
        )
    }
}

pub(crate) fn render(
    session: &Session,
    evidence: &Evidence,
    options: FeedOptions,
    partial: bool,
) -> String {
    let view = MonitorView::new(session, evidence, options);
    if partial {
        view.as_live().to_string()
    } else {
        view.to_string()
    }
}

struct DisplayFrame<'a> {
    report: u64,
    index: usize,
    frame: &'a Frame,
    frequency: String,
}

#[derive(Template)]
#[template(path = "page.html", blocks = ["live"])]
struct MonitorView<'a> {
    state: &'static str,
    description: &'static str,
    running: bool,
    stopping: bool,
    error: Option<&'a str>,
    elapsed: String,
    validated: u64,
    plan: ScanPlan,
    signals: [Signal; 11],
    counts: &'a Counts,
    filter_field: &'static str,
    filter_name: Option<&'static str>,
    receiver: Receiver,
    session_id: u128,
    frames: Vec<DisplayFrame<'a>>,
    retained_frames: usize,
    pages: usize,
    current: usize,
    paused: bool,
    hidden_types: usize,
    hidden_frames: usize,
    editor: Option<filters::Editor>,
}

impl<'a> MonitorView<'a> {
    fn new(session: &'a Session, evidence: &'a Evidence, options: FeedOptions) -> Self {
        let (state, description) = match session.phase {
            Phase::Idle => ("Standby", "Choose the signals you want RX1 to receive."),
            Phase::Running if evidence.segments == 0 => {
                ("Starting", "RX1 is starting acquisition.")
            }
            Phase::Running => ("Monitoring", "RX1 is monitoring the selected signals."),
            Phase::Stopping => ("Stopping", "Finishing capture and draining the decoders."),
            Phase::Stopped => (
                "Stopped",
                "Review this session or choose signals for a new scan.",
            ),
            Phase::Failed => (
                "Failed",
                "The monitor stopped with an error. Available records are shown below.",
            ),
        };
        let signals = signals::options(session.plan);
        let filter = options.filter(&signals);
        let filter_field = filter.map_or("all", |signal| signal.field);
        let filter_name = filter.map(|signal| signal.name);
        let protocol = filter.map(|signal| signal.name);
        let matching = evidence
            .recent
            .iter()
            .rev()
            .flat_map(|segment| {
                segment
                    .frames
                    .iter()
                    .enumerate()
                    .map(move |(index, frame)| (segment, index, frame))
            })
            .filter(|(_, _, frame)| protocol.is_none_or(|name| name == frame.kind.protocol()));
        let available = matching.clone().count();
        let matching = matching.filter(|(_, _, frame)| !options.hidden.contains(&frame.kind));
        let retained_frames = if options.hidden.is_empty() {
            available
        } else {
            matching.clone().count()
        };
        let hidden_frames = available - retained_frames;
        let editor = options
            .edit_types
            .then(|| filters::Editor::new(&signals, evidence, &options.hidden));
        let pages = retained_frames.div_ceil(FRAMES_PER_PAGE).max(1);
        let current = usize::from(options.page).clamp(1, pages);
        let frames = matching
            .skip((current - 1) * FRAMES_PER_PAGE)
            .take(FRAMES_PER_PAGE)
            .map(|(segment, index, frame)| DisplayFrame {
                report: segment.ordinal,
                index,
                frame,
                frequency: frame
                    .frequency_hz
                    .map_or_else(|| "—".to_owned(), format_frequency),
            })
            .collect();
        Self {
            state,
            description,
            running: session.phase == Phase::Running,
            stopping: session.phase == Phase::Stopping,
            error: session.error.as_deref(),
            elapsed: elapsed(session.started_at, session.ended_at),
            validated: evidence
                .counts
                .validated
                .values()
                .copied()
                .fold(0, u64::saturating_add),
            plan: session.plan,
            signals,
            counts: &evidence.counts,
            filter_field,
            filter_name,
            receiver: crate::progress::Activity::from(session).panel(),
            session_id: session_id(session),
            frames,
            retained_frames,
            pages,
            current,
            paused: options.pause,
            hidden_types: options.hidden.len(),
            hidden_frames,
            editor,
        }
    }
}

fn elapsed(start: Option<SystemTime>, end: Option<SystemTime>) -> String {
    let Some(start) = start else {
        return "—".to_owned();
    };
    let seconds = end
        .unwrap_or_else(SystemTime::now)
        .duration_since(start)
        .unwrap_or_default()
        .as_secs();
    let (hours, minutes, seconds) = (seconds / 3_600, seconds / 60 % 60, seconds % 60);
    format!("{hours:02}:{minutes:02}:{seconds:02}")
}

pub(super) fn session_id(session: &Session) -> u128 {
    session
        .started_at
        .and_then(|start| start.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map_or(0, |since_epoch| since_epoch.as_nanos())
}

pub(crate) fn format_frequency(hz: u64) -> String {
    let megahertz = hz / 1_000_000;
    let remainder = hz % 1_000_000;
    if remainder == 0 {
        return format!("{megahertz} MHz");
    }
    let decimals = format!("{remainder:06}");
    format!("{megahertz}.{} MHz", decimals.trim_end_matches('0'))
}
