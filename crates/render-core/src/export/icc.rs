//! The sRGB ICC profile embedded in every export.

use std::sync::OnceLock;

use moxcms::ColorProfile;

/// An ICC profile for IEC 61966-2-1 sRGB, the encoding of every export,
/// built in code by `moxcms` (no profile file is bundled).
pub fn srgb_icc_profile() -> &'static [u8] {
    static PROFILE: OnceLock<Vec<u8>> = OnceLock::new();
    PROFILE.get_or_init(|| {
        ColorProfile::new_srgb()
            .encode()
            .expect("the built-in sRGB profile encodes")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_profile_is_a_well_formed_rgb_display_profile() {
        let bytes = srgb_icc_profile();
        let declared = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
        assert_eq!(declared, bytes.len());
        assert_eq!(&bytes[36..40], b"acsp", "ICC signature");
        assert_eq!(&bytes[16..20], b"RGB ", "colour space");
        assert_eq!(&bytes[20..24], b"XYZ ", "profile connection space");
        let parsed = ColorProfile::new_from_slice(bytes).expect("moxcms reads it back");
        let srgb = ColorProfile::new_srgb();
        assert_eq!(parsed.red_colorant, srgb.red_colorant);
        assert_eq!(parsed.green_colorant, srgb.green_colorant);
        assert_eq!(parsed.blue_colorant, srgb.blue_colorant);
    }
}
