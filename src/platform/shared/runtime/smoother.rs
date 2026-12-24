use super::motion::{PendingMotion, PreHandoffBuffer, ReceiverPlacement};

pub(crate) struct MovementSmoother {
    pub(crate) active: bool,
    /// The last position actually injected.
    current: Option<(f64, f64)>,
    /// Pre-handoff motions and where accepted totals land; the placement
    /// also owns the target awaiting a committed injection.
    placement: ReceiverPlacement,
    buffer: PreHandoffBuffer,
    late_click: Option<LateClick>,
    resume_target: Option<(f64, f64)>,
}

struct LateClick {
    packet_seq: u32,
    position: (f64, f64),
}

impl MovementSmoother {
    pub(crate) fn new() -> Self {
        Self {
            active: false,
            current: None,
            placement: ReceiverPlacement::new(),
            buffer: PreHandoffBuffer::new(),
            late_click: None,
            resume_target: None,
        }
    }

    pub(crate) fn start_motion(
        &mut self,
        sender_id: u64,
        handoff_seq: u32,
        session_id: u64,
    ) -> Vec<(f64, f64)> {
        self.buffer.begin(handoff_seq);
        self.placement
            .begin_session(sender_id, handoff_seq, session_id);
        self.buffer
            .drain_for_replay(sender_id, session_id)
            .into_iter()
            .filter_map(|motion| {
                self.placement
                    .place(motion.packet_seq, motion.total_dx, motion.total_dy)
            })
            .collect()
    }

    pub(crate) fn matches_motion_session(&self, sender_id: u64, session_id: u64) -> bool {
        self.placement.matches_session(sender_id, session_id)
    }

    pub(crate) fn apply_remote_motion(
        &mut self,
        sender_id: u64,
        packet_seq: u32,
        session_id: u64,
        total_dx: i64,
        total_dy: i64,
    ) -> Option<(f64, f64)> {
        if !self.placement.matches_session(sender_id, session_id) {
            self.buffer.offer(PendingMotion {
                sender_id,
                session_id,
                packet_seq,
                total_dx,
                total_dy,
            });
            return None;
        }
        let target = self.placement.place(packet_seq, total_dx, total_dy);
        self.late_click = match target {
            Some(_) => None,
            None => self
                .placement
                .placed_before(packet_seq, total_dx, total_dy)
                .map(|position| LateClick {
                    packet_seq,
                    position,
                }),
        };
        target
    }

    pub(crate) fn aim_at_click(&mut self, packet_seq: u32) {
        let Some(click) = self
            .late_click
            .take()
            .filter(|click| click.packet_seq == packet_seq)
        else {
            return;
        };
        self.resume_target = self.placement.pending_target().or(self.current);
        self.placement.mark_pending(click.position.0, click.position.1);
    }

    pub(crate) fn resume_after_click(&mut self) {
        if let Some((x, y)) = self.resume_target.take() {
            self.placement.mark_pending(x, y);
        }
    }

    pub(crate) fn buffer_early_motion(
        &mut self,
        sender_id: u64,
        packet_seq: u32,
        session_id: u64,
        total_dx: i64,
        total_dy: i64,
    ) {
        self.buffer.offer(PendingMotion {
            sender_id,
            session_id,
            packet_seq,
            total_dx,
            total_dy,
        });
    }

    /// Called on each poll tick. Returns the position to inject, or None if
    /// no injection is needed this tick.
    pub(crate) fn tick(&self) -> Option<(f64, f64)> {
        if !self.active {
            return None;
        }
        self.placement
            .pending_target()
            .filter(|target| Some(*target) != self.current)
    }

    /// Commits a position after the operating system accepts the injection.
    /// Committing a position other than the pending target (the handoff
    /// entry point) leaves the pending target for the next tick.
    pub(crate) fn commit_injection(&mut self, position: (f64, f64)) {
        self.current = Some(position);
        if self.placement.pending_target() == Some(position) {
            self.placement.commit_pending();
        }
    }

    /// Activate movement tracking when TakeControl is received.
    pub(crate) fn activate(&mut self) {
        self.active = true;
        self.current = None;
        self.late_click = None;
        self.resume_target = None;
        self.placement.reset();
    }

    /// Deactivate movement tracking when ReleaseControl is received.
    pub(crate) fn deactivate(&mut self) {
        self.active = false;
        self.current = None;
        self.late_click = None;
        self.resume_target = None;
        self.placement.reset();
        self.buffer.reset();
    }

    /// Immediately snap to a position used for TakeControl initial placement.
    pub(crate) fn snap_to(&mut self, x: f64, y: f64) {
        self.current = Some((x, y));
        self.placement.place_at(x, y);
    }

    pub(crate) fn set_displays(
        &mut self,
        displays: Vec<crate::platform::DisplayBounds>,
        bounds: Option<crate::platform::DisplayBounds>,
        sender_bounds: Option<crate::platform::DisplayBounds>,
    ) {
        self.placement.set_displays(displays, bounds);
        self.placement.set_sender_display(sender_bounds);
    }
}

#[cfg(test)]
mod tests {
    use super::MovementSmoother;

    fn receiving_motion() -> MovementSmoother {
        let mut smoother = MovementSmoother::new();
        smoother.activate();
        smoother.snap_to(0.0, 0.0);
        smoother.start_motion(7, 10, 20);
        smoother
    }

    #[test]
    fn every_target_is_presented_immediately_including_reversals() {
        let mut smoother = receiving_motion();
        for (seq, x, y) in [(11, 10, 2), (12, 20, 4), (13, 15, -2), (14, 100, 0)] {
            smoother.apply_remote_motion(7, seq, 20, x, y);
            let target = (x as f64, y as f64);
            assert_eq!(smoother.tick(), Some(target));
            smoother.commit_injection(target);
            assert_eq!(smoother.tick(), None);
        }
    }

    #[test]
    fn stopped_motion_does_not_predict_or_retreat() {
        let mut smoother = receiving_motion();
        smoother.apply_remote_motion(7, 11, 20, 10, 0);
        smoother.commit_injection(smoother.tick().unwrap());
        smoother.apply_remote_motion(7, 12, 20, 20, 0);
        smoother.commit_injection(smoother.tick().unwrap());
        for _ in 0..100 {
            assert_eq!(smoother.tick(), None);
        }
        assert_eq!(smoother.current, Some((20.0, 0.0)));
    }

    #[test]
    fn failed_injection_remains_pending_until_committed() {
        let mut smoother = receiving_motion();
        smoother.apply_remote_motion(7, 11, 20, 10, 0);
        assert_eq!(smoother.tick(), Some((10.0, 0.0)));
        assert_eq!(smoother.current, Some((0.0, 0.0)));
        assert_eq!(smoother.tick(), Some((10.0, 0.0)));
        smoother.commit_injection((10.0, 0.0));
        assert_eq!(smoother.tick(), None);
    }

    #[test]
    fn packet_loss_and_reordering_preserve_latest_position() {
        let mut smoother = receiving_motion();
        smoother.apply_remote_motion(7, 11, 20, 10, 0);
        smoother.commit_injection(smoother.tick().unwrap());
        smoother.apply_remote_motion(7, 14, 20, 40, 0);
        assert_eq!(smoother.apply_remote_motion(7, 12, 20, 20, 0), None);
        assert_eq!(smoother.tick(), Some((40.0, 0.0)));
        smoother.commit_injection((40.0, 0.0));
        assert_eq!(smoother.apply_remote_motion(7, 14, 20, 40, 0), None);
        assert_eq!(smoother.tick(), None);
    }

    #[test]
    fn click_overtaken_by_motion_is_aimed_at_its_own_position() {
        let mut smoother = receiving_motion();
        smoother.apply_remote_motion(7, 11, 20, 10, 0);
        smoother.commit_injection(smoother.tick().unwrap());
        smoother.apply_remote_motion(7, 13, 20, 30, 0);
        smoother.commit_injection(smoother.tick().unwrap());

        assert_eq!(smoother.apply_remote_motion(7, 12, 20, 10, 0), None);
        smoother.aim_at_click(12);
        assert_eq!(smoother.tick(), Some((10.0, 0.0)));
        smoother.commit_injection((10.0, 0.0));
        smoother.resume_after_click();
        assert_eq!(smoother.tick(), Some((30.0, 0.0)));
    }

    #[test]
    fn click_in_order_leaves_the_newest_target_alone() {
        let mut smoother = receiving_motion();
        smoother.apply_remote_motion(7, 11, 20, 10, 0);
        smoother.apply_remote_motion(7, 12, 20, 10, 0);
        smoother.aim_at_click(12);
        assert_eq!(smoother.tick(), Some((10.0, 0.0)));
        smoother.commit_injection((10.0, 0.0));
        smoother.resume_after_click();
        assert_eq!(smoother.tick(), None);
    }

    #[test]
    fn overtaken_click_before_any_movement_uses_the_entry_point() {
        let mut smoother = receiving_motion();
        smoother.commit_injection((0.0, 0.0));
        smoother.apply_remote_motion(7, 12, 20, 30, 0);
        smoother.apply_remote_motion(7, 11, 20, 0, 0);
        smoother.aim_at_click(11);
        assert_eq!(smoother.tick(), None);
        smoother.commit_injection((30.0, 0.0));
        smoother.apply_remote_motion(7, 11, 20, 0, 0);
        smoother.aim_at_click(11);
        assert_eq!(smoother.tick(), Some((0.0, 0.0)));
    }

    #[test]
    fn motion_that_overtakes_its_handoff_is_replayed() {
        let mut smoother = MovementSmoother::new();
        smoother.buffer_early_motion(7, 11, 20, 10, 5);
        smoother.activate();
        smoother.snap_to(100.0, 50.0);
        smoother.start_motion(7, 10, 20);
        smoother.commit_injection((100.0, 50.0));
        assert_eq!(smoother.tick(), Some((110.0, 55.0)));
    }

    #[test]
    fn handoff_replays_buffered_motion_without_waiting() {
        let mut smoother = MovementSmoother::new();
        smoother.activate();
        smoother.snap_to(100.0, 50.0);
        assert_eq!(smoother.apply_remote_motion(7, 11, 20, 10, 5), None);
        assert_eq!(smoother.tick(), None);
        smoother.start_motion(7, 10, 20);
        // Committing the entry point must not swallow the replayed target.
        smoother.commit_injection((100.0, 50.0));
        assert_eq!(smoother.tick(), Some((110.0, 55.0)));
        smoother.deactivate();
        assert_eq!(smoother.tick(), None);
        smoother.activate();
        assert_eq!(smoother.tick(), None);
    }
}
