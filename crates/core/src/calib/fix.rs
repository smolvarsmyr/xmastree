//! Repair implausible LED positions using the fact that LEDs are strung on a wire: the
//! straight-line distance between neighbours can never exceed the wire spacing. An LED (or a
//! short run of up to three LEDs) that sits far from both of its neighbours while those
//! neighbours are close to each other is almost certainly a bad detection.
//!
//! Strip boundaries (`breaks`, the first global index of each additional strip) are respected:
//! the last LED of one strip is not expected to be near the first LED of the next.

/// Length of a run of consecutive LEDs that may be treated as a single outlier.
const MAX_RUN: usize = 3;

fn dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// Ranges of LEDs that belong to the same physical strip.
pub fn segments(n: usize, breaks: &[usize]) -> Vec<std::ops::Range<usize>> {
    let mut b: Vec<usize> = breaks.iter().copied().filter(|&x| x > 0 && x < n).collect();
    b.sort_unstable();
    b.dedup();
    let mut out = Vec::new();
    let mut start = 0;
    for x in b {
        out.push(start..x);
        start = x;
    }
    if start < n {
        out.push(start..n);
    }
    out
}

/// Median distance between consecutive LEDs of the same strip, ignoring LEDs flagged in `skip`.
pub fn typical_gap(points: &[[f32; 3]], breaks: &[usize], skip: Option<&[bool]>) -> f32 {
    let mut gaps = Vec::new();
    for seg in segments(points.len(), breaks) {
        for i in seg.start..seg.end.saturating_sub(1) {
            if skip.is_some_and(|s| s[i] || s[i + 1]) {
                continue;
            }
            gaps.push(dist(points[i], points[i + 1]));
        }
    }
    if gaps.is_empty() {
        return 0.0;
    }
    gaps.sort_by(|a, b| a.total_cmp(b));
    gaps[gaps.len() / 2]
}

/// Find LEDs whose position is inconsistent with their neighbours.
pub fn find_outliers(points: &[[f32; 3]], breaks: &[usize], factor: f32) -> Vec<usize> {
    let typical = typical_gap(points, breaks, None);
    if typical <= 0.0 {
        return Vec::new();
    }
    let limit = typical * factor;
    let mut bad = vec![false; points.len()];
    for seg in segments(points.len(), breaks) {
        let (s, e) = (seg.start, seg.end);
        if e - s < 3 {
            continue;
        }
        // bad_gap[j]: gap between LED j and j+1 is too long.
        let bad_gap: Vec<bool> = (s..e - 1).map(|j| dist(points[j], points[j + 1]) > limit).collect();
        let gap_bad = |j: usize| bad_gap[j - s];
        for j in s..e - 1 {
            if !gap_bad(j) {
                continue;
            }
            // Interior run j+1..=j2 bounded by long gaps on both sides.
            for j2 in j + 1..(j + 1 + MAX_RUN).min(e - 1) {
                if gap_bad(j2) {
                    let span = (j2 - j + 1) as f32;
                    if dist(points[j], points[j2 + 1]) <= limit * span {
                        for b in bad.iter_mut().take(j2 + 1).skip(j + 1) {
                            *b = true;
                        }
                    }
                    break;
                }
            }
            // Run at the start of the strip: s..=j with a long gap after it and none before.
            if j - s < MAX_RUN && (s..j).all(|k| !gap_bad(k)) && j + 2 < e && !gap_bad(j + 1) {
                for b in bad.iter_mut().take(j + 1).skip(s) {
                    *b = true;
                }
            }
            // Run at the end of the strip: j+1..e with a long gap before it and none after.
            if e - 1 - j <= MAX_RUN && (j + 1..e - 1).all(|k| !gap_bad(k)) && j > s && !gap_bad(j - 1) {
                for b in bad.iter_mut().take(e).skip(j + 1) {
                    *b = true;
                }
            }
        }
    }
    bad.iter().enumerate().filter(|(_, b)| **b).map(|(i, _)| i).collect()
}

/// Replace flagged LEDs by linear interpolation between the nearest good LEDs on the same
/// strip, or copy the nearest good LED at the ends of a strip. Returns false if a strip
/// has no good LEDs at all (those positions are left untouched).
pub fn interpolate(points: &mut [[f32; 3]], bad: &[bool], breaks: &[usize]) -> bool {
    let mut ok = true;
    for seg in segments(points.len(), breaks) {
        let good: Vec<usize> = seg.clone().filter(|&i| !bad[i]).collect();
        if good.is_empty() {
            ok = false;
            continue;
        }
        for i in seg.clone() {
            if !bad[i] {
                continue;
            }
            let prev = good.iter().rev().find(|&&g| g < i).copied();
            let next = good.iter().find(|&&g| g > i).copied();
            points[i] = match (prev, next) {
                (Some(a), Some(b)) => {
                    let t = (i - a) as f32 / (b - a) as f32;
                    let (pa, pb) = (points[a], points[b]);
                    [pa[0] + (pb[0] - pa[0]) * t, pa[1] + (pb[1] - pa[1]) * t, pa[2] + (pb[2] - pa[2]) * t]
                }
                (Some(a), None) => points[a],
                (None, Some(b)) => points[b],
                (None, None) => points[i],
            };
        }
    }
    ok
}

/// Find and repair outliers, repeating a few times since fixing one can expose another.
/// Returns the indices that were changed.
pub fn fix_outliers(points: &mut [[f32; 3]], breaks: &[usize], factor: f32) -> Vec<usize> {
    let mut fixed: Vec<usize> = Vec::new();
    for _ in 0..3 {
        let found = find_outliers(points, breaks, factor);
        if found.is_empty() {
            break;
        }
        let mut bad = vec![false; points.len()];
        for &i in &found {
            bad[i] = true;
        }
        interpolate(points, &bad, breaks);
        fixed.extend(found);
    }
    fixed.sort_unstable();
    fixed.dedup();
    fixed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(n: usize) -> Vec<[f32; 3]> {
        (0..n).map(|i| [i as f32 * 0.1, 0.0, 0.0]).collect()
    }

    #[test]
    fn single_and_run_outliers() {
        let mut p = line(30);
        p[5] = [5.0, 5.0, 5.0];
        p[12] = [-3.0, 2.0, 0.0];
        p[13] = [-3.1, 2.0, 0.0];
        let found = find_outliers(&p, &[], 2.5);
        assert_eq!(found, vec![5, 12, 13]);
        let fixed = fix_outliers(&mut p, &[], 2.5);
        assert_eq!(fixed, vec![5, 12, 13]);
        assert!((p[5][0] - 0.5).abs() < 1e-5);
        assert!((p[13][0] - 1.3).abs() < 1e-5);
    }

    #[test]
    fn ends_and_breaks() {
        let mut p = line(20);
        p[0] = [9.0, 9.0, 9.0];
        p[19] = [-9.0, 0.0, 0.0];
        // A strip boundary at 10 with a big jump is fine.
        for q in p.iter_mut().take(19).skip(10) {
            q[2] += 4.0;
        }
        let found = find_outliers(&p, &[10], 2.5);
        assert_eq!(found, vec![0, 19]);
        let found_no_break = find_outliers(&p, &[], 2.5);
        assert!(found_no_break.contains(&0));
    }

    #[test]
    fn interpolation_respects_breaks() {
        let mut p = line(6);
        let bad = [false, false, true, true, false, false];
        interpolate(&mut p, &bad, &[3]);
        assert_eq!(p[2], p[1]); // end of first strip copies its last good LED
        assert_eq!(p[3], p[4]); // start of second strip copies its first good LED
    }
}
