//! 3D simplex noise (after Stefan Gustavson's public-domain reference implementation).
//! Output is roughly in `-1..=1` and is smooth and deterministic.

const PERM: [u8; 256] = [
    151, 160, 137, 91, 90, 15, 131, 13, 201, 95, 96, 53, 194, 233, 7, 225, 140, 36, 103, 30, 69, 142,
    8, 99, 37, 240, 21, 10, 23, 190, 6, 148, 247, 120, 234, 75, 0, 26, 197, 62, 94, 252, 219, 203, 117,
    35, 11, 32, 57, 177, 33, 88, 237, 149, 56, 87, 174, 20, 125, 136, 171, 168, 68, 175, 74, 165, 71,
    134, 139, 48, 27, 166, 77, 146, 158, 231, 83, 111, 229, 122, 60, 211, 133, 230, 220, 105, 92, 41,
    55, 46, 245, 40, 244, 102, 143, 54, 65, 25, 63, 161, 1, 216, 80, 73, 209, 76, 132, 187, 208, 89,
    18, 169, 200, 196, 135, 130, 116, 188, 159, 86, 164, 100, 109, 198, 173, 186, 3, 64, 52, 217, 226,
    250, 124, 123, 5, 202, 38, 147, 118, 126, 255, 82, 85, 212, 207, 206, 59, 227, 47, 16, 58, 17, 182,
    189, 28, 42, 223, 183, 170, 213, 119, 248, 152, 2, 44, 154, 163, 70, 221, 153, 101, 155, 167, 43,
    172, 9, 129, 22, 39, 253, 19, 98, 108, 110, 79, 113, 224, 232, 178, 185, 112, 104, 218, 246, 97,
    228, 251, 34, 242, 193, 238, 210, 144, 12, 191, 179, 162, 241, 81, 51, 145, 235, 249, 14, 239,
    107, 49, 192, 214, 31, 181, 199, 106, 157, 184, 84, 204, 176, 115, 121, 50, 45, 127, 4, 150, 254,
    138, 236, 205, 93, 222, 114, 67, 29, 24, 72, 243, 141, 128, 195, 78, 66, 215, 61, 156, 180,
];

const GRAD3: [[f64; 3]; 12] = [
    [1.0, 1.0, 0.0],
    [-1.0, 1.0, 0.0],
    [1.0, -1.0, 0.0],
    [-1.0, -1.0, 0.0],
    [1.0, 0.0, 1.0],
    [-1.0, 0.0, 1.0],
    [1.0, 0.0, -1.0],
    [-1.0, 0.0, -1.0],
    [0.0, 1.0, 1.0],
    [0.0, -1.0, 1.0],
    [0.0, 1.0, -1.0],
    [0.0, -1.0, -1.0],
];

#[inline]
fn perm(i: i64) -> i64 {
    PERM[(i & 255) as usize] as i64
}

#[inline]
fn corner(t: f64, g: usize, x: f64, y: f64, z: f64) -> f64 {
    if t < 0.0 {
        0.0
    } else {
        let t = t * t;
        let gr = GRAD3[g];
        t * t * (gr[0] * x + gr[1] * y + gr[2] * z)
    }
}

pub fn simplex3(x: f64, y: f64, z: f64) -> f64 {
    const F3: f64 = 1.0 / 3.0;
    const G3: f64 = 1.0 / 6.0;
    let s = (x + y + z) * F3;
    let i = (x + s).floor();
    let j = (y + s).floor();
    let k = (z + s).floor();
    let t = (i + j + k) * G3;
    let x0 = x - (i - t);
    let y0 = y - (j - t);
    let z0 = z - (k - t);

    let (i1, j1, k1, i2, j2, k2) = if x0 >= y0 {
        if y0 >= z0 {
            (1, 0, 0, 1, 1, 0)
        } else if x0 >= z0 {
            (1, 0, 0, 1, 0, 1)
        } else {
            (0, 0, 1, 1, 0, 1)
        }
    } else if y0 < z0 {
        (0, 0, 1, 0, 1, 1)
    } else if x0 < z0 {
        (0, 1, 0, 0, 1, 1)
    } else {
        (0, 1, 0, 1, 1, 0)
    };

    let x1 = x0 - i1 as f64 + G3;
    let y1 = y0 - j1 as f64 + G3;
    let z1 = z0 - k1 as f64 + G3;
    let x2 = x0 - i2 as f64 + 2.0 * G3;
    let y2 = y0 - j2 as f64 + 2.0 * G3;
    let z2 = z0 - k2 as f64 + 2.0 * G3;
    let x3 = x0 - 1.0 + 3.0 * G3;
    let y3 = y0 - 1.0 + 3.0 * G3;
    let z3 = z0 - 1.0 + 3.0 * G3;

    let ii = i as i64;
    let jj = j as i64;
    let kk = k as i64;
    let g0 = (perm(ii + perm(jj + perm(kk))) % 12) as usize;
    let g1 = (perm(ii + i1 + perm(jj + j1 + perm(kk + k1))) % 12) as usize;
    let g2 = (perm(ii + i2 + perm(jj + j2 + perm(kk + k2))) % 12) as usize;
    let g3 = (perm(ii + 1 + perm(jj + 1 + perm(kk + 1))) % 12) as usize;

    let n0 = corner(0.6 - x0 * x0 - y0 * y0 - z0 * z0, g0, x0, y0, z0);
    let n1 = corner(0.6 - x1 * x1 - y1 * y1 - z1 * z1, g1, x1, y1, z1);
    let n2 = corner(0.6 - x2 * x2 - y2 * y2 - z2 * z2, g2, x2, y2, z2);
    let n3 = corner(0.6 - x3 * x3 - y3 * y3 - z3 * z3, g3, x3, y3, z3);
    (32.0 * (n0 + n1 + n2 + n3)).clamp(-1.0, 1.0)
}

/// Fractal (octave) noise built from [`simplex3`], normalised to roughly `-1..=1`.
pub fn fbm3(x: f64, y: f64, z: f64, octaves: u32) -> f64 {
    let mut sum = 0.0;
    let mut amp = 1.0;
    let mut freq = 1.0;
    let mut norm = 0.0;
    for _ in 0..octaves.clamp(1, 8) {
        sum += amp * simplex3(x * freq, y * freq, z * freq);
        norm += amp;
        amp *= 0.5;
        freq *= 2.0;
    }
    sum / norm
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_and_continuity() {
        let mut min: f64 = 1.0;
        let mut max: f64 = -1.0;
        for i in 0..20000 {
            let f = i as f64 * 0.037;
            let v = simplex3(f, f * 0.7 + 3.0, -f * 1.3);
            min = min.min(v);
            max = max.max(v);
            let w = simplex3(f + 1e-4, f * 0.7 + 3.0, -f * 1.3);
            assert!((v - w).abs() < 0.01);
        }
        assert!(min < -0.6 && max > 0.6, "{min} {max}");
    }
}
