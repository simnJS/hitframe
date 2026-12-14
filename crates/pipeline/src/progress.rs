//! Throttled progress reports.

use std::time::{Duration, Instant};

use crate::{Progress, Stage};

/// Minimum time between two frame-progress reports.
const INTERVAL: Duration = Duration::from_millis(100);
/// Window the render speed is measured over.
const FPS_WINDOW: Duration = Duration::from_secs(1);

/// Where each stage starts in the overall fraction.
fn stage_start(stage: Stage) -> f32 {
    match stage {
        Stage::Preparing => 0.0,
        Stage::Simulating => 0.02,
        Stage::Audio => 0.05,
        Stage::Rendering => 0.08,
        Stage::Finalizing => 0.98,
        Stage::Done => 1.0,
    }
}

pub(crate) struct Reporter<'a> {
    sink: &'a mut dyn FnMut(&Progress),
    stage: Stage,
    frames_total: u64,
    frames_done: u64,
    last_emit: Option<Instant>,
    /// (instant, frames done) samples over the last `FPS_WINDOW`.
    samples: std::collections::VecDeque<(Instant, u64)>,
    render_fps: f32,
}

impl<'a> Reporter<'a> {
    pub fn new(sink: &'a mut dyn FnMut(&Progress)) -> Self {
        Reporter {
            sink,
            stage: Stage::Preparing,
            frames_total: 0,
            frames_done: 0,
            last_emit: None,
            samples: Default::default(),
            render_fps: 0.0,
        }
    }

    /// Enter `stage` (always reported).
    pub fn stage(&mut self, stage: Stage) {
        self.stage = stage;
        self.emit(Instant::now());
    }

    /// Rendering starts: `frames_total` is known.
    pub fn start_frames(&mut self, frames_total: u64) {
        self.frames_total = frames_total;
        self.frames_done = 0;
        self.samples.clear();
        self.samples.push_back((Instant::now(), 0));
        self.stage(Stage::Rendering);
    }

    /// One more frame is done (reported at most every `INTERVAL`, and at the last one).
    #[cfg(test)]
    pub fn frame_done(&mut self) {
        self.set_frames_done(self.frames_done + 1);
    }

    /// `frames_done` frames are done in all (reported at most every
    /// `INTERVAL`, and at the last one).
    pub fn set_frames_done(&mut self, frames_done: u64) {
        if frames_done == self.frames_done {
            return;
        }
        self.frames_done = frames_done;
        let now = Instant::now();
        let due = self.last_emit.is_none_or(|t| now - t >= INTERVAL);
        if due || self.frames_done == self.frames_total {
            self.samples.push_back((now, self.frames_done));
            while self.samples.len() > 2 && now - self.samples[1].0 >= FPS_WINDOW {
                self.samples.pop_front();
            }
            let (t0, f0) = self.samples[0];
            let dt = (now - t0).as_secs_f32();
            if dt > 0.0 {
                self.render_fps = (self.frames_done - f0) as f32 / dt;
            }
            self.emit(now);
        }
    }

    fn emit(&mut self, now: Instant) {
        self.last_emit = Some(now);
        let start = stage_start(self.stage);
        let fraction = if self.stage == Stage::Rendering && self.frames_total > 0 {
            let end = stage_start(Stage::Finalizing);
            start + (end - start) * self.frames_done as f32 / self.frames_total as f32
        } else {
            start
        };
        (self.sink)(&Progress {
            stage: self.stage,
            fraction,
            frames_done: self.frames_done,
            frames_total: self.frames_total,
            render_fps: self.render_fps,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_are_throttled_and_monotonic() {
        let mut seen = Vec::new();
        {
            let mut sink = |p: &Progress| seen.push(p.clone());
            let mut r = Reporter::new(&mut sink);
            r.stage(Stage::Preparing);
            r.stage(Stage::Simulating);
            r.start_frames(1000);
            for _ in 0..1000 {
                r.frame_done();
            }
            r.stage(Stage::Finalizing);
            r.stage(Stage::Done);
        }
        // Stages, the start of rendering, the first frame, the last frame, end.
        assert!(seen.len() <= 8, "{}", seen.len());
        assert!(seen.windows(2).all(|w| w[0].fraction <= w[1].fraction));
        let last_frame = seen.iter().rfind(|p| p.stage == Stage::Rendering).unwrap();
        assert_eq!(
            (last_frame.frames_done, last_frame.frames_total),
            (1000, 1000)
        );
        assert_eq!(seen.last().unwrap().fraction, 1.0);
        assert!(
            seen.iter()
                .filter(|p| p.stage == Stage::Rendering)
                .all(|p| p.frames_total == 1000)
        );
    }
}
