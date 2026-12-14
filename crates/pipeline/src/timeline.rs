//! Which map times the video shows.

use osu_sim::Simulation;
use serde::{Deserialize, Serialize};

/// Video time kept before the first object starts appearing when the intro is
/// skipped (seconds).
const INTRO_LEAD_S: f64 = 1.5;
/// Video time kept after the last object ends (seconds).
const OUTRO_S: f64 = 2.0;
/// Video time from the play's end to the renderer's results transition.
const RESULTS_DELAY_S: f64 = 1.0;

/// The video's timeline: frame `i` shows map time `start + i / fps * 1000 * clock_rate`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Timeline {
    /// Map time (ms) at video time 0.
    pub start: f64,
    pub frames: u64,
    pub fps: u32,
    /// Map ms per video ms (1.5 with DT…).
    pub clock_rate: f64,
}

impl Timeline {
    /// The whole play: from the song's start (or shortly before the first
    /// object when `skip_intro`) to a little after the last object.
    pub fn for_play(sim: &Simulation, fps: u32, skip_intro: bool) -> Timeline {
        let rate = clock_rate(sim);
        let first = sim.first_object_time();
        let appear = first - sim.difficulty.preempt.max(0.0);
        // The song starts at -lead_in; a map whose first object appears
        // earlier than that starts with it.
        let song_start = (-sim.info.audio_lead_in.max(0.0)).min(appear - 0.5 * 1000.0 * rate);
        let start = if skip_intro {
            (appear - INTRO_LEAD_S * 1000.0 * rate).max(song_start)
        } else {
            song_start
        };
        Self::between(
            start,
            last_play_time(sim) + OUTRO_S * 1000.0 * rate,
            fps,
            rate,
        )
    }

    /// Append the results and return the start of the music fade, in video seconds.
    pub(crate) fn with_results(
        mut self,
        sim: &Simulation,
        results_screen_s: f32,
    ) -> (Timeline, Option<f64>) {
        let fade = (results_screen_s > 0.0).then(|| {
            self.frames += (f64::from(results_screen_s) * f64::from(self.fps)).ceil() as u64;
            (last_play_time(sim) - self.start) / self.clock_rate / 1000.0 + RESULTS_DELAY_S
        });
        (self, fade)
    }

    /// Map times `start..end` (ms).
    pub fn between(start: f64, end: f64, fps: u32, clock_rate: f64) -> Timeline {
        let fps = fps.max(1);
        let video_s = ((end - start) / clock_rate / 1000.0).max(0.0);
        Timeline {
            start,
            frames: ((video_s * fps as f64).ceil() as u64).max(1),
            fps,
            clock_rate,
        }
    }

    /// Map time of frame `i`.
    pub fn map_time(&self, frame: u64) -> f64 {
        self.start + frame as f64 * 1000.0 * self.clock_rate / self.fps as f64
    }

    /// Map times of every frame.
    pub fn map_times(&self) -> Vec<f64> {
        (0..self.frames).map(|i| self.map_time(i)).collect()
    }

    /// Video length in seconds.
    pub fn duration_s(&self) -> f64 {
        self.frames as f64 / self.fps as f64
    }

    /// Map time at the end of the video.
    pub fn end(&self) -> f64 {
        self.map_time(self.frames)
    }
}

fn last_play_time(sim: &Simulation) -> f64 {
    sim.results
        .iter()
        .map(|r| r.judged_at)
        .filter(|t| t.is_finite())
        .fold(sim.last_object_time(), f64::max)
}

pub(crate) fn clock_rate(sim: &Simulation) -> f64 {
    let r = sim.difficulty.clock_rate;
    if r.is_finite() && r > 0.0 { r } else { 1.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sim(first: f64, last: f64, lead_in: f64, rate: f64) -> Simulation {
        let mut s = osu_renderer::demo::simulation();
        let shift = first - s.first_object_time();
        for o in &mut s.objects {
            o.start_time += shift;
            o.end_time += shift;
        }
        let k = (last - first) / (s.last_object_time() - first);
        for o in &mut s.objects {
            o.start_time = first + (o.start_time - first) * k;
            o.end_time = first + (o.end_time - first) * k;
        }
        for r in &mut s.results {
            r.judged_at = f64::NAN;
        }
        s.info.audio_lead_in = lead_in;
        s.difficulty.preempt = 450.0;
        s.difficulty.clock_rate = rate;
        s
    }

    #[test]
    fn skip_intro_starts_before_the_first_object() {
        let s = sim(10_000.0, 60_000.0, 0.0, 1.0);
        let t = Timeline::for_play(&s, 60, true);
        assert_eq!(t.start, 10_000.0 - 450.0 - 1500.0);
        assert!((t.end() - 62_000.0).abs() < 1000.0 / 60.0 + 1e-9);
        assert!(t.end() >= 62_000.0);
        assert_eq!(t.map_time(60), t.start + 1000.0);

        let full = Timeline::for_play(&s, 60, false);
        assert_eq!(full.start, 0.0);
        assert_eq!(full.frames, 62 * 60);
    }

    #[test]
    fn lead_in_and_early_objects_move_the_start_back() {
        let s = sim(1_000.0, 5_000.0, 2_000.0, 1.0);
        assert_eq!(Timeline::for_play(&s, 60, false).start, -2_000.0);
        // Skipping only cuts into the lead-in.
        assert_eq!(
            Timeline::for_play(&s, 60, true).start,
            1_000.0 - 450.0 - 1500.0
        );
        let s = sim(1_000.0, 5_000.0, 200.0, 1.0);
        assert_eq!(Timeline::for_play(&s, 60, true).start, -200.0);
        let s = sim(200.0, 5_000.0, 0.0, 1.0);
        assert_eq!(
            Timeline::for_play(&s, 60, false).start,
            200.0 - 450.0 - 500.0
        );
    }

    #[test]
    fn clock_rate_scales_map_time_per_frame() {
        let s = sim(10_000.0, 40_000.0, 0.0, 1.5);
        let t = Timeline::for_play(&s, 60, true);
        assert_eq!(t.start, 10_000.0 - 450.0 - 2250.0);
        assert_eq!(t.map_time(60) - t.start, 1500.0);
        let video_s = (40_000.0 + 3000.0 - t.start) / 1.5 / 1000.0;
        assert_eq!(t.frames, (video_s * 60.0_f64).ceil() as u64);
    }

    #[test]
    fn results_extend_the_play_in_video_seconds_and_start_the_music_fade() {
        let mut s = sim(10_000.0, 40_000.0, 0.0, 1.5);
        s.results.last_mut().unwrap().judged_at = 40_150.0;
        let play = Timeline::for_play(&s, 60, true);
        assert_eq!(play.with_results(&s, 0.0), (play, None));

        let (video, fade) = play.with_results(&s, 3.5);
        assert_eq!(video.start, play.start);
        assert_eq!(video.frames, play.frames + 210);
        assert!((video.duration_s() - play.duration_s() - 3.5).abs() < 1e-9);
        assert!((video.end() - play.end() - 5_250.0).abs() < 1e-9);
        assert_eq!(fade, Some((40_150.0 - play.start) / 1500.0 + 1.0));
    }
}
