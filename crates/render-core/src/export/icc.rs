//! The ICC profiles embedded in exports: sRGB, or Display P3.

use std::sync::OnceLock;

use image_domain::OutputSpace;
use moxcms::ColorProfile;

/// An ICC profile for IEC 61966-2-1 sRGB, the default encoding of exports,
/// built in code by `moxcms` (no profile file is bundled).
pub fn srgb_icc_profile() -> &'static [u8] {
    static PROFILE: OnceLock<Vec<u8>> = OnceLock::new();
    PROFILE.get_or_init(|| {
        ColorProfile::new_srgb()
            .encode()
            .expect("the built-in sRGB profile encodes")
    })
}

/// An ICC profile for Display P3 (P3 primaries, D65 white, the sRGB
/// transfer curve), built in code by `moxcms`.
pub fn display_p3_icc_profile() -> &'static [u8] {
    static PROFILE: OnceLock<Vec<u8>> = OnceLock::new();
    PROFILE.get_or_init(|| {
        ColorProfile::new_display_p3()
            .encode()
            .expect("the built-in Display P3 profile encodes")
    })
}

/// The profile for pixels encoded in `output`.
pub fn icc_profile(output: OutputSpace) -> &'static [u8] {
    match output {
        OutputSpace::Srgb => srgb_icc_profile(),
        OutputSpace::DisplayP3 => display_p3_icc_profile(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_well_formed(bytes: &[u8], expected: &ColorProfile) {
        let declared = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
        assert_eq!(declared, bytes.len());
        assert_eq!(&bytes[36..40], b"acsp", "ICC signature");
        assert_eq!(&bytes[16..20], b"RGB ", "colour space");
        assert_eq!(&bytes[20..24], b"XYZ ", "profile connection space");
        let parsed = ColorProfile::new_from_slice(bytes).expect("moxcms reads it back");
        assert_eq!(parsed.red_colorant, expected.red_colorant);
        assert_eq!(parsed.green_colorant, expected.green_colorant);
        assert_eq!(parsed.blue_colorant, expected.blue_colorant);
    }

    #[test]
    fn the_profile_is_a_well_formed_rgb_display_profile() {
        assert_well_formed(srgb_icc_profile(), &ColorProfile::new_srgb());
    }

    #[test]
    fn the_display_p3_profile_has_p3_colorants() {
        let bytes = display_p3_icc_profile();
        assert_well_formed(bytes, &ColorProfile::new_display_p3());
        let p3 = ColorProfile::new_from_slice(bytes).expect("reads back");
        assert_ne!(p3.red_colorant, ColorProfile::new_srgb().red_colorant);
        assert_eq!(icc_profile(OutputSpace::DisplayP3), bytes);
        assert_eq!(icc_profile(OutputSpace::Srgb), srgb_icc_profile());
    }
}
