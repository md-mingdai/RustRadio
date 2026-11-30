//! Cuefield automix planning engine (port of the pure-logic JS decision
//! modules under `cuefield/`). The crate plans transitions and walks the
//! resulting timelines ([`executor`]); the actual audio rendering lives in
//! the host.

pub mod adapter;
pub mod boundary_evidence;
pub mod bridge;
pub mod contracts;
pub mod cue_profile;
pub mod executor;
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

pub use adapter::{BeatMap, CameraBeat, EdgeEvidence, ExitBias};
pub use boundary_evidence::{
    choose_end_crossfade_duration, evaluate_cadence_boundary, BoundaryEvidence,
    CadenceBoundaryEvaluation, EndCrossfadeOptions,
};
pub use bridge::{
    build_live_tail_evidence, plan_transition, AnalysisSummary, ChosenPlan,
    LiveEndCrossfadeDiagnostics, PlanError, PlanResult, TransitionRequest,
};
pub use executor::{DeckControl, ExecutorReport, TimelineExecutor};
pub use transition_window_planner::{CadenceFallback, CadenceRejection, TailEvidence};
pub use types::{
    Candidate, CueProfile, Evaluation, RoutePolicy, StructureMap, TimelineAction, TrackMeta,
};