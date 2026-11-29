//! Cuefield automix planning engine (port of the pure-logic JS decision
//! modules under `cuefield/`). This crate plans transitions; playback
//! execution lives elsewhere.

pub mod adapter;
pub mod bridge;
pub mod contracts;
pub mod cue_profile;
pub mod lrc_anchors;
pub mod lyric_link;
pub mod musical_profile;
pub mod numeric;
pub mod recipe_planner;
pub mod section_candidates;
pub mod structure_map;
pub mod transition_evaluator;
pub mod transition_router;
pub mod transition_window_planner;
pub mod types;

#[cfg(test)]
mod tests;

pub use adapter::{BeatMap, CameraBeat};
pub use bridge::{
    plan_transition, AnalysisSummary, ChosenPlan, ExitBias, PlanError, PlanResult,
    TransitionRequest,
};
pub use types::{
    Candidate, CueProfile, Evaluation, RoutePolicy, StructureMap, TimelineAction, TrackMeta,
};