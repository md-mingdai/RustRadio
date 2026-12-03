//! Timeline executor: converts a cuefield [`TimelineAction`] list into deck
//! operations on a running mix.
//!
//! Port of the scheduling half of
//! `public/js/modules/05-playback/18-cuefield-automix-integration.js`
//! (`cuefieldApplyTimelineAction` and the wall-clock loop that walks the
//! timeline): actions are anchored to the outgoing track's exit point, fired
//! once when their `t` offset comes due, honoring `optional_when_late` /
//! `max_late_ms`. Deck operations are abstracted behind [`DeckControl`] so the
//! host (mr-app over mr-audio) can map them to whichever engine it runs, and
//! tests can assert the dispatch record without any audio device.

use crate::types::TimelineAction;

/// Deck operations the executor can request. Implementors map these onto the
/// dual-deck engine; unsupported operations may be ignored but should log.
///
/// All `duration_ms` values are milliseconds; `*_gain` values are 0..1.
pub trait DeckControl {
    /// Start `deck` at `at_sec` with the given initial gain (the timeline's
    /// `play` action carries `volume`, usually 0).
    fn play(&mut self, deck: &str, at_sec: f64, initial_gain: f64);
    /// Stop/pause a deck.
    fn stop(&mut self, deck: &str);
    /// Ramp a deck gain; `curve` is the recipe curve name ("equal-power-in",
    /// "equal-power-out" or "" for linear).
    fn set_volume(&mut self, deck: &str, gain: f64, duration_ms: f64, curve: &str);
    /// Promote the incoming deck to the main deck.
    fn handoff(&mut self);
    /// Set the playback rate (0.94..1.06), gliding over `glide_ms`.
    fn set_rate(&mut self, deck: &str, rate: f64, glide_ms: f64);
    /// Set a filter stage; `kind` is the timeline `type` string (lowpass /
    /// highpass / lowshelf / peaking / highshelf), `value` 0..1 where 1 is
    /// open.
    fn set_filter(&mut self, deck: &str, kind: &str, value: f64, duration_ms: f64);
    /// Echo send: on/off with feedback/wet; `delay_beats` at `bpm`.
    fn set_echo(
        &mut self,
        deck: &str,
        enabled: bool,
        feedback: f64,
        wet: f64,
        delay_beats: f64,
        bpm: f64,
        tail_ms: f64,
    );
    /// Looping the outgoing tail; `start_at` is the deck position to loop.
    fn set_loop(
        &mut self,
        deck: &str,
        enabled: bool,
        start_at: f64,
        bpm: f64,
        loop_beats: f64,
        slip: bool,
    );
    /// Bass shelf target (0..1, 1 = flat).
    fn set_bass(&mut self, deck: &str, value: f64, duration_ms: f64);
    /// Rhythmic pump on the outgoing deck.
    fn duck(
        &mut self,
        deck: &str,
        bpm: f64,
        depth: f64,
        pulses: f64,
        beats: f64,
        attack_ms: f64,
        hold_ms: f64,
        release_ms: f64,
    );
    /// Spectral reveal (low/mid/high 0..1) over `duration_ms`.
    fn spectrum(&mut self, deck: &str, low: f64, mid: f64, high: f64, duration_ms: f64);
}

/// Result of one executor tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExecutorReport {
    /// Actions dispatched during this tick.
    pub dispatched: u32,
    /// Every action has been consumed.
    pub done: bool,
    /// The handoff action fired (at or before this tick).
    pub handoff_fired: bool,
}

/// Walks a timeline against a wall clock.
#[derive(Debug, Clone)]
pub struct TimelineExecutor {
    actions: Vec<TimelineAction>,
    /// Wall-clock second corresponding to `origin_t` on the timeline.
    origin: f64,
    /// Timeline second for the anchor (usually `mix_start`).
    origin_t: f64,
    next: usize,
    handoff_fired: bool,
}

impl TimelineExecutor {
    /// Anchors `timeline` so that timeline time `origin_t` happens at wall
    /// time `origin` (monotonic seconds, e.g. the egui input clock).
    ///
    /// Actions earlier than `origin_t` fire on the first [`Self::tick`] with a
    /// lateness measured from the anchor, so ramps that already passed are
    /// skipped when marked optional or applied immediately otherwise.
    pub fn new(timeline: &[TimelineAction], origin: f64, origin_t: f64) -> Self {
        let mut actions = timeline.to_vec();
        // Original `normalizeAction` (17-cuefield-timeline-executor.js:104):
        // a deck-B `play` scheduled before the anchor has its start position
        // pushed forward by the elapsed pre-roll, so the incoming deck begins
        // exactly where it would have if the action had fired on time. Without
        // this the B deck starts late and every beat lands behind the mix.
        for action in &mut actions {
            if action.deck.eq_ignore_ascii_case("B")
                && action.op == "play"
                && action.t < origin_t
            {
                let pre_roll = origin_t - action.t;
                let at = action.at.unwrap_or(0.0) + pre_roll;
                action.at = Some(at.max(0.0));
            }
        }
        actions.sort_by(|a, b| {
            a.t.partial_cmp(&b.t)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        Self {
            actions,
            origin,
            origin_t,
            next: 0,
            handoff_fired: false,
        }
    }

    /// Re-anchors the executor (e.g. after a seek that moves the exit point).
    pub fn reanchor(&mut self, origin: f64, origin_t: f64) {
        self.origin = origin;
        self.origin_t = origin_t;
    }

    /// Timeline time of the next pending action, if any.
    pub fn next_action_t(&self) -> Option<f64> {
        self.actions.get(self.next).map(|a| a.t)
    }

    /// Wall-clock time at which the handoff action fires, if present.
    pub fn handoff_wall_time(&self) -> Option<f64> {
        self.actions
            .iter()
            .filter(|a| a.op == "handoff")
            .next_back()
            .map(|a| self.wall_of(a.t))
    }

    /// True once every action has been consumed.
    pub fn is_done(&self) -> bool {
        self.next >= self.actions.len()
    }

    fn wall_of(&self, t: f64) -> f64 {
        self.origin + (t - self.origin_t)
    }

    /// Dispatches every action due at `now`.
    pub fn tick(&mut self, now: f64, deck: &mut dyn DeckControl) -> ExecutorReport {
        let mut dispatched = 0u32;
        while self.next < self.actions.len() {
            let action = &self.actions[self.next];
            let due = self.wall_of(action.t);
            // 1 ms scheduling epsilon so a tick landing exactly on the due
            // time still fires.
            if due > now + 0.001 {
                break;
            }
            let late_ms = ((now - due) * 1000.0).max(0.0);
            let optional = action.optional_when_late.unwrap_or(false);
            let max_late = action.max_late_ms.unwrap_or(120.0);
            if !(optional && late_ms > max_late) {
                dispatch(deck, action);
                dispatched += 1;
            }
            if action.op == "handoff" {
                // The deck host swaps A/B on handoff; any remaining actions
                // refer to the pre-swap decks and must not touch the slots
                // afterwards (the outgoing audio is discarded by the swap).
                self.handoff_fired = true;
                self.next = self.actions.len();
                break;
            }
            self.next += 1;
        }
        ExecutorReport {
            dispatched,
            done: self.is_done(),
            handoff_fired: self.handoff_fired,
        }
    }
}

/// Maps one action onto the deck host. Unknown ops are ignored (the recipe
/// vocabulary is fixed; anything else is a planner bug).
pub fn dispatch(deck: &mut dyn DeckControl, action: &TimelineAction) {
    match action.op.as_str() {
        "play" => deck.play(
            &action.deck,
            action.at.unwrap_or(0.0),
            action.volume.unwrap_or(0.0),
        ),
        "stop" => deck.stop(&action.deck),
        "volume" => deck.set_volume(
            &action.deck,
            action.value.unwrap_or(1.0),
            action.duration.unwrap_or(0.0),
            action.curve.as_deref().unwrap_or(""),
        ),
        "handoff" => deck.handoff(),
        "rate" => deck.set_rate(
            &action.deck,
            action.value.unwrap_or(1.0),
            action.duration.unwrap_or(0.0),
        ),
        "filter" => deck.set_filter(
            &action.deck,
            action.filter_type.as_deref().unwrap_or("lowpass"),
            action.value.unwrap_or(1.0),
            action.duration.unwrap_or(0.0),
        ),
        "echo" => deck.set_echo(
            &action.deck,
            action.enabled.unwrap_or(false),
            action.feedback.unwrap_or(0.0),
            action.wet.unwrap_or(0.0),
            action.delay_beats.unwrap_or(0.5),
            action.bpm.unwrap_or(120.0),
            action.tail_ms.unwrap_or(0.0),
        ),
        "loop" => deck.set_loop(
            &action.deck,
            action.enabled.unwrap_or(false),
            action.start_at.unwrap_or(0.0),
            action.bpm.unwrap_or(120.0),
            action.loop_beats.unwrap_or(1.0),
            action.slip.unwrap_or(false),
        ),
        "bass" => deck.set_bass(
            &action.deck,
            action.value.unwrap_or(1.0),
            action.duration.unwrap_or(0.0),
        ),
        "duck" => deck.duck(
            &action.deck,
            action.bpm.unwrap_or(120.0),
            action.depth.unwrap_or(0.0),
            action.pulses.unwrap_or(1.0),
            action.beats.unwrap_or(1.0),
            action.attack.unwrap_or(0.0),
            action.hold.unwrap_or(0.0),
            action.release.unwrap_or(0.0),
        ),
        "spectrum" => deck.spectrum(
            &action.deck,
            action.low.unwrap_or(1.0),
            action.mid.unwrap_or(1.0),
            action.high.unwrap_or(1.0),
            action.duration.unwrap_or(0.0),
        ),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct MockDeck {
        calls: Vec<String>,
    }

    impl DeckControl for MockDeck {
        fn play(&mut self, deck: &str, at_sec: f64, initial_gain: f64) {
            self.calls
                .push(format!("play {deck} at={at_sec:.3} gain={initial_gain:.3}"));
        }
        fn stop(&mut self, deck: &str) {
            self.calls.push(format!("stop {deck}"));
        }
        fn set_volume(&mut self, deck: &str, gain: f64, duration_ms: f64, curve: &str) {
            self.calls
                .push(format!("volume {deck} {gain:.3} {duration_ms:.0} {curve}"));
        }
        fn handoff(&mut self) {
            self.calls.push("handoff".to_string());
        }
        fn set_rate(&mut self, deck: &str, rate: f64, glide_ms: f64) {
            self.calls.push(format!("rate {deck} {rate:.3} {glide_ms:.0}"));
        }
        fn set_filter(&mut self, deck: &str, kind: &str, value: f64, duration_ms: f64) {
            self.calls
                .push(format!("filter {deck} {kind} {value:.3} {duration_ms:.0}"));
        }
        fn set_echo(
            &mut self,
            deck: &str,
            enabled: bool,
            feedback: f64,
            wet: f64,
            _delay_beats: f64,
            _bpm: f64,
            _tail_ms: f64,
        ) {
            self.calls
                .push(format!("echo {deck} on={enabled} fb={feedback:.2} wet={wet:.2}"));
        }
        fn set_loop(
            &mut self,
            deck: &str,
            enabled: bool,
            _start_at: f64,
            _bpm: f64,
            _loop_beats: f64,
            _slip: bool,
        ) {
            self.calls.push(format!("loop {deck} on={enabled}"));
        }
        fn set_bass(&mut self, deck: &str, value: f64, duration_ms: f64) {
            self.calls
                .push(format!("bass {deck} {value:.3} {duration_ms:.0}"));
        }
        fn duck(
            &mut self,
            deck: &str,
            _bpm: f64,
            depth: f64,
            _pulses: f64,
            _beats: f64,
            _attack_ms: f64,
            _hold_ms: f64,
            _release_ms: f64,
        ) {
            self.calls.push(format!("duck {deck} {depth:.2}"));
        }
        fn spectrum(&mut self, deck: &str, low: f64, mid: f64, high: f64, duration_ms: f64) {
            self.calls.push(format!(
                "spectrum {deck} {low:.2}/{mid:.2}/{high:.2} {duration_ms:.0}"
            ));
        }
    }

    fn action(t: f64, deck: &str, op: &str) -> TimelineAction {
        TimelineAction::new(t, deck, op)
    }

    #[test]
    fn fires_in_order_at_due_times() {
        let mut play = action(-3.0, "B", "play");
        play.at = Some(0.0);
        let mut rise = action(-3.0, "B", "volume");
        rise.value = Some(1.0);
        rise.duration = Some(2800.0);
        let handoff = action(1.0, "B", "handoff");
        let mut exec = TimelineExecutor::new(&[play, rise, handoff], 10.0, -3.0);
        let mut deck = MockDeck::default();

        // At anchor time the play/volume pair fires.
        let report = exec.tick(10.0, &mut deck);
        assert_eq!(report.dispatched, 2);
        assert!(!report.handoff_fired);
        assert_eq!(deck.calls[0], "play B at=0.000 gain=0.000");

        // Handoff is due at origin + (1 - (-3)) = 14.0.
        let report = exec.tick(13.5, &mut deck);
        assert_eq!(report.dispatched, 0);
        assert!(!report.handoff_fired);
        let report = exec.tick(14.0, &mut deck);
        assert_eq!(report.dispatched, 1);
        assert!(report.handoff_fired);
        assert!(report.done);
        assert_eq!(deck.calls.last().unwrap(), "handoff");
        assert_eq!(exec.handoff_wall_time(), Some(14.0));
    }

    #[test]
    fn late_optional_actions_are_skipped() {
        let mut late = action(-1.0, "B", "spectrum");
        late.optional_when_late = Some(true);
        late.max_late_ms = Some(200.0);
        let mut keep = action(-1.0, "B", "volume");
        keep.value = Some(0.5);
        let handoff = action(0.0, "B", "handoff");
        // Anchor two seconds after the action was due: 1 s late > 200 ms.
        let mut exec = TimelineExecutor::new(&[late, keep, handoff], 100.0, 0.0);
        let mut deck = MockDeck::default();
        let report = exec.tick(101.0, &mut deck);
        // spectrum skipped, volume + handoff fired (handoff not late-gated).
        assert_eq!(report.dispatched, 2);
        assert!(deck.calls.iter().any(|c| c.starts_with("volume")));
        assert!(!deck.calls.iter().any(|c| c.starts_with("spectrum")));
    }

    #[test]
    fn pre_roll_play_advances_the_start_position() {
        // A deck-B play scheduled before the anchor is shifted forward by the
        // pre-roll (original `normalizeAction`), so the incoming track starts
        // where it would have if it had fired on time.
        let mut play = action(-2.0, "B", "play");
        play.at = Some(4.0);
        let handoff = action(0.0, "B", "handoff");
        let mut exec = TimelineExecutor::new(&[play, handoff], 50.0, 0.0);
        let mut deck = MockDeck::default();
        exec.tick(50.0, &mut deck);
        assert_eq!(deck.calls[0], "play B at=6.000 gain=0.000");
    }

    #[test]
    fn next_action_and_reanchor() {
        let a = action(0.0, "B", "play");
        let b = action(2.0, "B", "volume");
        let c = action(5.0, "B", "handoff");
        let mut exec = TimelineExecutor::new(&[a, b, c], 0.0, 0.0);
        let mut deck = MockDeck::default();
        assert_eq!(exec.next_action_t(), Some(0.0));
        exec.tick(0.0, &mut deck);
        assert_eq!(exec.next_action_t(), Some(2.0));
        exec.reanchor(10.0, 2.0);
        // Volume now due at 10.0, handoff at 13.0.
        exec.tick(10.0, &mut deck);
        assert_eq!(exec.next_action_t(), Some(5.0));
        let report = exec.tick(13.0, &mut deck);
        assert!(report.handoff_fired);
    }

    #[test]
    fn handoff_consumes_the_rest() {
        // Actions after the handoff must never fire: the host swaps decks and
        // post-swap slot references would hit the wrong track.
        let handoff = action(0.0, "B", "handoff");
        let mut tail = action(1.0, "A", "volume");
        tail.value = Some(0.0);
        let mut exec = TimelineExecutor::new(&[handoff, tail], 0.0, 0.0);
        let mut deck = MockDeck::default();
        let report = exec.tick(5.0, &mut deck);
        assert!(report.done);
        assert!(report.handoff_fired);
        assert_eq!(deck.calls, vec!["handoff".to_string()]);
        assert_eq!(exec.next_action_t(), None);
    }

    #[test]
    fn dispatch_maps_payloads() {
        let mut deck = MockDeck::default();
        let mut echo = action(0.0, "A", "echo");
        echo.enabled = Some(true);
        echo.feedback = Some(0.56);
        echo.wet = Some(0.34);
        dispatch(&mut deck, &echo);
        assert_eq!(deck.calls[0], "echo A on=true fb=0.56 wet=0.34");

        let mut filt = action(0.0, "B", "filter");
        filt.filter_type = Some("lowpass".to_string());
        filt.value = Some(0.4);
        dispatch(&mut deck, &filt);
        assert_eq!(deck.calls[1], "filter B lowpass 0.400 0");

        let mut spec = action(0.0, "B", "spectrum");
        spec.low = Some(0.8);
        spec.mid = Some(0.5);
        spec.high = Some(0.2);
        dispatch(&mut deck, &spec);
        assert_eq!(deck.calls[2], "spectrum B 0.80/0.50/0.20 0");

        // Unknown ops are ignored silently.
        dispatch(&mut deck, &action(0.0, "B", "nonsense"));
        assert_eq!(deck.calls.len(), 3);
    }
}
