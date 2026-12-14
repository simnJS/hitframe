use crate::{
    Beatmap, Difficulty,
    any::difficulty::skills::{skill::Skill, strain_skill::StrainSkill},
    model::mode::ConvertError,
    osu::convert::prepare_map,
};

use super::difficulty::{DifficultyValues, skills::OsuSkills};

/// The result of calculating the strains on a osu! map.
///
/// Suitable to plot the difficulty of a map over time.
///
/// Each list holds one value per [`OsuStrains::SECTION_LEN`] section, in
/// chronological order and in clock-rate adjusted time. The first section
/// ends at the first multiple of [`OsuStrains::SECTION_LEN`] at or after the
/// map's second object.
///
/// Since osu!'s 2026 Q2 update, aim is a variable-length strain skill and
/// speed and reading are harmonic (per-object) skills: their values are the
/// highest per-object difficulty within each section. Flashlight is still a
/// regular strain skill and keeps its own section peaks.
#[derive(Clone, Debug, PartialEq)]
pub struct OsuStrains {
    /// Strain peaks of the aim skill.
    pub aim: Vec<f64>,
    /// Strain peaks of the aim skill without sliders.
    pub aim_no_sliders: Vec<f64>,
    /// Strain peaks of the speed skill.
    pub speed: Vec<f64>,
    /// Strain peaks of the flashlight skill.
    pub flashlight: Vec<f64>,
    /// Strain peaks of the reading skill.
    pub reading: Vec<f64>,
}

impl OsuStrains {
    /// Time between two strains in ms.
    pub const SECTION_LEN: f64 = 400.0;
}

pub fn strains(difficulty: &Difficulty, map: &Beatmap) -> Result<OsuStrains, ConvertError> {
    let map = prepare_map(difficulty, map)?;

    let DifficultyValues {
        osu_objects,
        skills:
            OsuSkills {
                aim,
                aim_no_sliders,
                speed,
                flashlight,
                reading,
            },
        attrs: _,
    } = DifficultyValues::calculate(difficulty, &map);

    let clock_rate = difficulty.get_clock_rate();

    // The first hit object has no difficulty object
    let start_times: Vec<f64> = osu_objects
        .iter()
        .skip(1)
        .map(|h| h.start_time / clock_rate)
        .collect();

    let peaks = |values: &[f64]| section_peaks(&start_times, values);

    Ok(OsuStrains {
        aim: peaks(aim.get_object_difficulties()),
        aim_no_sliders: peaks(aim_no_sliders.get_object_difficulties()),
        speed: peaks(speed.get_object_difficulties()),
        flashlight: flashlight.into_current_strain_peaks(),
        reading: peaks(reading.get_object_difficulties()),
    })
}

/// Highest value per [`OsuStrains::SECTION_LEN`] section, with the same
/// section boundaries as a `StrainSkill` (empty sections are `0.0`).
fn section_peaks(start_times: &[f64], values: &[f64]) -> Vec<f64> {
    let mut peaks = Vec::new();

    let Some(&first) = start_times.first().filter(|_| !values.is_empty()) else {
        return peaks;
    };

    let mut section_end = f64::ceil(first / OsuStrains::SECTION_LEN) * OsuStrains::SECTION_LEN;
    let mut section_peak = 0.0;

    for (&time, &value) in start_times.iter().zip(values) {
        while time > section_end {
            peaks.push(section_peak);
            section_peak = 0.0;
            section_end += OsuStrains::SECTION_LEN;
        }

        section_peak = f64::max(section_peak, value);
    }

    peaks.push(section_peak);

    peaks
}
