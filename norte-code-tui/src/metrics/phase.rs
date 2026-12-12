//! Closed set of frame-loop phases and the associated timing summaries.
use std::time::Duration;

/// A phase of one loop iteration.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Phase {
    /// Draining the client's event channel.
    Drain,
    /// Rebuilding page data after new server state.
    Refresh,
    /// Copying state into the view tree.
    SyncChrome,
    /// Advancing animations.
    Tick,
    /// Waiting for terminal input.
    Poll,
    /// Painting a frame.
    Draw,
    /// Sampling process counters.
    Process,
}

impl Phase {
    pub(crate) const ALL: [Self; 7] = [
        Self::Drain,
        Self::Refresh,
        Self::SyncChrome,
        Self::Tick,
        Self::Poll,
        Self::Draw,
        Self::Process,
    ];

    pub(super) const fn index(self) -> usize {
        match self {
            Self::Drain => 0,
            Self::Refresh => 1,
            Self::SyncChrome => 2,
            Self::Tick => 3,
            Self::Poll => 4,
            Self::Draw => 5,
            Self::Process => 6,
        }
    }

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Drain => "drain",
            Self::Refresh => "refresh",
            Self::SyncChrome => "sync",
            Self::Tick => "tick",
            Self::Poll => "poll",
            Self::Draw => "draw",
            Self::Process => "proc",
        }
    }
}

/// Last, mean and worst duration of one phase.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct PhaseTiming {
    pub(crate) last: Duration,
    pub(crate) average: Duration,
    pub(crate) max: Duration,
}

/// Timing for every loop phase.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct PhaseTimings {
    drain: PhaseTiming,
    refresh: PhaseTiming,
    sync_chrome: PhaseTiming,
    tick: PhaseTiming,
    poll: PhaseTiming,
    draw: PhaseTiming,
    process: PhaseTiming,
}

impl PhaseTimings {
    pub(super) fn set(&mut self, phase: Phase, timing: PhaseTiming) {
        match phase {
            Phase::Drain => self.drain = timing,
            Phase::Refresh => self.refresh = timing,
            Phase::SyncChrome => self.sync_chrome = timing,
            Phase::Tick => self.tick = timing,
            Phase::Poll => self.poll = timing,
            Phase::Draw => self.draw = timing,
            Phase::Process => self.process = timing,
        }
    }

    pub(crate) fn get(self, phase: Phase) -> PhaseTiming {
        match phase {
            Phase::Drain => self.drain,
            Phase::Refresh => self.refresh,
            Phase::SyncChrome => self.sync_chrome,
            Phase::Tick => self.tick,
            Phase::Poll => self.poll,
            Phase::Draw => self.draw,
            Phase::Process => self.process,
        }
    }
}
