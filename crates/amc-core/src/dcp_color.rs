use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Rec. 709 (BT.1886 gamma 2.4) → DCI X'Y'Z' (SMPTE ST 428-1 gamma 2.6, 48/52.37 normalization)
/// color conversion for Digital Cinema Package (DCP) picture essence.
///
/// Ported from Swift `DCPColorConversion.swift` (modelled on DCP-o-matic's default transform).
/// FFmpeg's implicit `format=xyz12le` uses 2.2 source gamma and omits the DCI 48/52.37
/// luminance normalization, causing D65 white to clip at Z = 1.089 and shift highlights yellow.
/// Baking the exact math into a `.cube` 3D LUT and passing `gbrp12le` to `libopenjpeg`
/// preserves highlight neutrality and accurate cinema luminance.
pub const SOURCE_GAMMA: f64 = 2.4;
pub const DCI_GAMMA: f64 = 2.6;
pub const DCI_NORMALIZATION: f64 = 48.0 / 52.37;
pub const DEFAULT_LUT_SIZE: usize = 65;

/// Rec. 709 / sRGB primaries, D65 white, to CIE XYZ (white point intentionally unadapted
/// because DCI projectors reproduce D65 directly from D65 XYZ).
pub const REC709_TO_XYZ: [[f64; 3]; 3] = [
    [0.412_456_4, 0.357_576_1, 0.180_437_5],
    [0.212_672_9, 0.715_152_2, 0.072_175_0],
    [0.019_333_9, 0.119_192_0, 0.950_304_1],
];

/// Converts gamma-encoded Rec. 709 RGB (`0.0..=1.0`) to DCI X'Y'Z' code values (`0.0..=1.0`).
pub fn rec709_to_dci_xyz_prime(red: f64, green: f64, blue: f64) -> (f64, f64, f64) {
    let lin = [
        red.clamp(0.0, 1.0).powf(SOURCE_GAMMA),
        green.clamp(0.0, 1.0).powf(SOURCE_GAMMA),
        blue.clamp(0.0, 1.0).powf(SOURCE_GAMMA),
    ];
    let inv_gamma = 1.0 / DCI_GAMMA;
    let mut out = [0.0f64; 3];
    for (row_idx, row) in REC709_TO_XYZ.iter().enumerate() {
        let xyz = (row[0] * lin[0] + row[1] * lin[1] + row[2] * lin[2]) * DCI_NORMALIZATION;
        out[row_idx] = xyz.clamp(0.0, 1.0).powf(inv_gamma);
    }
    (out[0], out[1], out[2])
}

/// Generates an Adobe `.cube` 3D LUT (red varies fastest, as FFmpeg `lut3d` expects).
pub fn generate_dcp_cube_lut(size: usize) -> String {
    let n = size.clamp(2, 65);
    let mut text = String::with_capacity(n * n * n * 28 + 64);
    text.push_str("TITLE \"Rec.709 (BT.1886) to DCI XYZ\"\n");
    text.push_str(&format!("LUT_3D_SIZE {n}\n"));
    let scale = (n - 1) as f64;
    for b in 0..n {
        let bf = b as f64 / scale;
        for g in 0..n {
            let gf = g as f64 / scale;
            for r in 0..n {
                let rf = r as f64 / scale;
                let (x, y, z) = rec709_to_dci_xyz_prime(rf, gf, bf);
                use std::fmt::Write as _;
                let _ = writeln!(text, "{x:.6} {y:.6} {z:.6}");
            }
        }
    }
    text
}

/// Returns the cached `.cube` LUT file path inside `base_dir/AagedalDCP/`, writing it
/// atomically on first use so concurrent DCP exports never read a half-written LUT.
pub fn ensure_dcp_lut_file(base_dir: &Path) -> std::io::Result<PathBuf> {
    let dir = base_dir.join("AagedalDCP");
    let path = dir.join("rec709-bt1886-to-dci-xyz-v1.cube");
    if path.is_file() && fs::metadata(&path).is_ok_and(|m| m.len() > 1024) {
        return Ok(path);
    }
    fs::create_dir_all(&dir)?;
    let tmp = dir.join(format!(
        ".rec709-bt1886-to-dci-xyz-v1.{}.tmp",
        uuid::Uuid::new_v4()
    ));
    let cube = generate_dcp_cube_lut(DEFAULT_LUT_SIZE);
    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(cube.as_bytes())?;
        f.sync_all()?;
    }
    if fs::rename(&tmp, &path).is_err() {
        let _ = fs::remove_file(&tmp);
        if !path.is_file() {
            fs::write(&path, cube)?;
        }
    }
    Ok(path)
}

/// Escapes a path value for FFmpeg filter options (double-escaped for option list + filtergraph).
pub fn escape_ffmpeg_filter_path(value: &str) -> String {
    fn escape(input: &str, specials: &[char]) -> String {
        let mut out = String::with_capacity(input.len() + 8);
        for ch in input.chars() {
            if ch == '\\' || ch == '\'' || specials.contains(&ch) {
                out.push('\\');
            }
            out.push(ch);
        }
        out
    }
    escape(&escape(value, &[':']), &['[', ']', ',', ';'])
}

/// Returns the FFmpeg video filter chain converting full-range RGB to DCI X'Y'Z' in `gbrp12le`.
pub fn dcp_lut_filter_chain(lut_path: &Path) -> String {
    let escaped = escape_ffmpeg_filter_path(&lut_path.to_string_lossy());
    format!("format=gbrp16le,lut3d=file={escaped}:interp=tetrahedral,format=gbrp12le")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn black_and_d65_white_map_to_valid_unclipped_dci_xyz() {
        let (bx, by, bz) = rec709_to_dci_xyz_prime(0.0, 0.0, 0.0);
        assert_eq!((bx, by, bz), (0.0, 0.0, 0.0));

        // D65 white (1, 1, 1): Z_d65 ≈ 1.0888, scaled by 48/52.37 ≈ 0.9979 -> unclipped (< 1.0)!
        let (wx, wy, wz) = rec709_to_dci_xyz_prime(1.0, 1.0, 1.0);
        assert!(wx > 0.94 && wx < 0.97, "wx={wx}");
        assert!(wy > 0.96 && wy < 0.98, "wy={wy}");
        assert!(wz > 0.99 && wz < 1.0, "wz={wz} should not clip at 1.0");
    }

    #[test]
    fn generates_valid_cube_lut_and_caches_atomically() {
        let small = generate_dcp_cube_lut(4);
        let lines: Vec<&str> = small.lines().collect();
        assert_eq!(lines[0], "TITLE \"Rec.709 (BT.1886) to DCI XYZ\"");
        assert_eq!(lines[1], "LUT_3D_SIZE 4");
        assert_eq!(lines.len(), 2 + 4 * 4 * 4);
        assert_eq!(lines[2], "0.000000 0.000000 0.000000");

        let dir = tempfile::tempdir().unwrap();
        let lut = ensure_dcp_lut_file(dir.path()).unwrap();
        assert!(lut.is_file());
        let filter = dcp_lut_filter_chain(&lut);
        assert!(filter.contains("lut3d=file="));
        assert!(filter.ends_with("format=gbrp12le"));
    }
}
