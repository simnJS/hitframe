use crate::model::beatmap::BeatmapAttributes;

pub fn calculate_difficulty_peppy_stars(
    map_attrs: &BeatmapAttributes,
    object_count: i32,
    drain_len: i32,
) -> i32 {
    /*
     * WARNING: DO NOT TOUCH IF YOU DO NOT KNOW WHAT YOU ARE DOING
     *
     * Operations here are performed in extremely specific order,
     * the choice of using or not using locals is intentional,
     * and the casts with their ordering are intentional.
     * Every choice of the above factors is designed such that the generated code matches the code emitted by stable.
     * Being as close to stable matters for two reasons:
     * - to be able to provide the best conversion of stable scores into standardised scoring on unified leaderboards
     * - this function has secondary usage in the performance point algorithm for miss count estimation
     */

    // osu!'s #39172: single-precision ratio, double-precision sum
    #[expect(clippy::cast_possible_truncation, reason = "C# casts to float")]
    let object_to_drain_ratio: f32 = if drain_len != 0 {
        f32::clamp(
            (f64::from(object_count) / f64::from(drain_len) * 8.0) as f32,
            0.0,
            16.0,
        )
    } else {
        16.0
    };

    let sum = f64::from(map_attrs.hp())
        + f64::from(map_attrs.od())
        + f64::from(map_attrs.cs())
        + f64::from(object_to_drain_ratio);

    // `Math.Round` rounds half to even
    (sum / 38.0 * 5.0).round_ties_even() as i32
}
