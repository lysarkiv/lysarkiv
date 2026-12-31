// SPDX-License-Identifier: GPL-3.0-only
// film-model: a Rust port of spektrafilm by Andrea Volpato.
//! A look: every setting of one film simulation, with spektrafilm's
//! defaults (`runtime/params_schema.py`) and its per-stock presets
//! (`runtime/params_builder.py`).

use crate::colour::{ColourSpace, Encoding};
use crate::couplers::Couplers;
use crate::curves::Chemistry;
use crate::data::presets::{CouplerPresets, GrainPresets, NeutralFilters};
use crate::data::profile::{Antihalation, Profile, StockUse, Support};
use crate::error::Result;
use crate::gamut::{InputGamut, OutputGamut};
use crate::grain::GrainParams;

/// What the film becomes.
#[derive(Clone, Debug)]
pub enum Output {
    /// Printed on this paper (or print film), then scanned
    /// (`input > film > print > scan`).
    Print(Box<Profile>),
    /// The film itself scanned (`input > film > scan`).
    Scan,
}

/// Halation and in-emulsion scatter (`HalationParams`, without the
/// highlight boost).
#[derive(Clone, Debug, PartialEq)]
pub struct Halation {
    pub active: bool,
    pub scatter_amount: f64,
    pub scatter_spatial_scale: f64,
    pub halation_amount: f64,
    pub halation_spatial_scale: f64,
    pub scatter_core_um: [f64; 3],
    pub scatter_tail_um: [f64; 3],
    pub scatter_tail_weight: [f64; 3],
    pub halation_strength: [f64; 3],
    pub halation_first_sigma_um: [f64; 3],
    pub halation_n_bounces: u32,
    pub halation_bounce_decay: f64,
    pub halation_renormalize: bool,
}

impl Default for Halation {
    fn default() -> Self {
        Halation {
            active: true,
            scatter_amount: 1.0,
            scatter_spatial_scale: 1.0,
            halation_amount: 1.0,
            halation_spatial_scale: 1.0,
            scatter_core_um: [2.2, 2.0, 1.6],
            scatter_tail_um: [9.3, 9.7, 9.1],
            scatter_tail_weight: [0.78, 0.65, 0.67],
            halation_strength: [0.05, 0.015, 0.0],
            halation_first_sigma_um: [65.0; 3],
            halation_n_bounces: 3,
            halation_bounce_decay: 0.5,
            halation_renormalize: true,
        }
    }
}

impl Halation {
    /// `_apply_halation_preset`: by use and anti-halation backing, for
    /// film only.
    pub fn for_film(film: &Profile) -> Halation {
        let mut h = Halation::default();
        if film.info.support != Support::Film {
            return h;
        }
        let sigma = match film.info.stock_use {
            StockUse::Still => 65.0,
            StockUse::Cine => 50.0,
        };
        h.halation_first_sigma_um = [sigma; 3];
        h.halation_strength = match film.info.antihalation {
            Antihalation::Strong => [0.015, 0.005, 0.0],
            Antihalation::Weak => [0.08, 0.02, 0.0],
            Antihalation::No => [0.30, 0.10, 0.015],
        };
        h
    }
}

/// The enlarger (`EnlargerParams`, without preflash, lens blur and
/// diffusion filters).
#[derive(Clone, Debug, PartialEq)]
pub struct Enlarger {
    /// Light source name (see [`crate::spectral::illuminant`]).
    pub illuminant: String,
    pub print_exposure: f64,
    /// Follow the camera exposure in the print (`print_exposure_compensation`).
    pub print_exposure_compensation: bool,
    /// Expose a mid-grey to the same print density whatever the film
    /// (`normalize_print_exposure`).
    pub normalize_print_exposure: bool,
    /// The neutral C, M, Y filters, Kodak CC units.
    pub neutral_filters: [f64; 3],
    pub y_filter_shift: f64,
    pub m_filter_shift: f64,
}

impl Default for Enlarger {
    fn default() -> Self {
        Enlarger {
            illuminant: "TH-KG3".into(),
            print_exposure: 1.0,
            print_exposure_compensation: true,
            normalize_print_exposure: true,
            neutral_filters: [0.0, 65.0, 55.0],
            y_filter_shift: 0.0,
            m_filter_shift: 0.0,
        }
    }
}

/// The scanner (`ScannerParams`, without lens blur and black/white
/// correction).
#[derive(Clone, Debug, PartialEq)]
pub struct Scanner {
    /// `(sigma px, amount)`.
    pub unsharp_mask: (f64, f64),
    /// A gain on the scanned light, 1 (spektrafilm's) by default. A slide
    /// viewed at 1 shows clear film just below white, so reaching mid-grey
    /// needs extra camera exposure that pushes highlights onto the flat end
    /// of the curve. A scanner brightens the slide instead
    /// ([`Self::SLIDE_VIEW_GAIN`]); spektrafilm has no equivalent.
    pub view_gain: f64,
}

impl Scanner {
    /// The gain a slide scanner's levels give, about 0.6 stop. With
    /// mid-grey matched, it brings Provia 100F's and Velvia 50's grey ramps
    /// within about 1 to 3 L* of Fotufilm's, whose slide view lifts the
    /// film's mid-scale to 18% (`reversalBalance`).
    pub const SLIDE_VIEW_GAIN: f64 = 1.5;
}

impl Default for Scanner {
    fn default() -> Self {
        Scanner {
            unsharp_mask: (0.7, 0.7),
            view_gain: 1.0,
        }
    }
}

/// The presets a pack provides (#476), all optional. Missing presets leave
/// spektrafilm's schema defaults.
#[derive(Clone, Debug, Default)]
pub struct StockData {
    pub couplers: Option<CouplerPresets>,
    pub grain: Option<GrainPresets>,
    pub neutral_filters: Option<NeutralFilters>,
}

/// One film simulation's settings.
#[derive(Clone, Debug)]
pub struct Look {
    pub film: Profile,
    pub output: Output,
    pub film_chemistry: Chemistry,
    pub print_chemistry: Chemistry,
    /// The input's linear RGB space (spektrafilm's default is ProPhoto).
    pub input_space: ColourSpace,
    pub input_gamut: Option<InputGamut>,
    pub output_space: ColourSpace,
    pub output_gamut: Option<OutputGamut>,
    pub encoding: Encoding,
    /// Camera exposure, stops.
    pub exposure_ev: f64,
    /// Camera Black Pro-Mist strength, in commercial grades (0 = off).
    pub camera_diffusion_strength: f64,
    pub halation: Halation,
    pub couplers: Couplers,
    pub grain: GrainParams,
    pub enlarger: Enlarger,
    pub scanner: Scanner,
}

impl Look {
    /// spektrafilm's defaults for this film and output, with the stock's
    /// presets applied (`digest_params`). Fails if a preset does not fit
    /// this film.
    pub fn new(film: Profile, output: Output, data: &StockData) -> Result<Look> {
        let halation = Halation::for_film(&film);
        let couplers = data
            .couplers
            .as_ref()
            .map_or_else(|| Ok(Couplers::default()), |p| p.for_film(&film))?;
        let grain = data
            .grain
            .as_ref()
            .map_or_else(|| Ok(GrainParams::default()), |p| p.for_film(&film))?;
        let mut look = Look {
            film,
            output,
            film_chemistry: Chemistry::default(),
            print_chemistry: Chemistry::default(),
            input_space: ColourSpace::ProPhoto,
            input_gamut: Some(InputGamut::default()),
            output_space: ColourSpace::Srgb,
            output_gamut: Some(OutputGamut::default()),
            encoding: Encoding::Srgb,
            exposure_ev: 0.0,
            camera_diffusion_strength: 0.0,
            halation,
            couplers,
            grain,
            enlarger: Enlarger::default(),
            scanner: Scanner::default(),
        };
        look.apply_neutral_filters(data.neutral_filters.as_ref());
        Ok(look)
    }

    /// `apply_database_neutral_print_filters`: the filters for this paper,
    /// enlarger light and film, or (0, 50, 50) when the table lacks them.
    /// Call again after changing the enlarger's illuminant.
    pub fn apply_neutral_filters(&mut self, filters: Option<&NeutralFilters>) {
        let paper = match &self.output {
            Output::Print(p) => p.info.stock.as_str(),
            Output::Scan => "",
        };
        self.enlarger.neutral_filters = filters
            .and_then(|f| f.get(paper, &self.enlarger.illuminant, &self.film.info.stock))
            .unwrap_or(NeutralFilters::FALLBACK);
    }

    /// Crosstalk development on or off ([`Couplers::crosstalk_strength`]).
    /// Off always turns it off. On keeps a strength the stock's presets set
    /// (zero included, which keeps spektrafilm's couplers) and otherwise
    /// uses [`Couplers::CROSSTALK_STRENGTH`] when the film is a colour
    /// slide whose layers record the colours their dyes absorb
    /// ([`crate::couplers::records_complements`]). It changes nothing for
    /// negatives, black and white, and false-colour films. A lab model for
    /// comparisons: Lysarkiv's app keeps it off.
    pub fn develop_crosstalk(&mut self, on: bool) {
        let c = &mut self.couplers;
        if !on {
            c.crosstalk_strength = Some(0.0);
        } else if c.crosstalk_strength.is_none() && crate::couplers::crosstalk_applies(&self.film) {
            c.crosstalk_strength = Some(Couplers::CROSSTALK_STRENGTH);
        }
    }

    /// Grey-referenced couplers on or off ([`Couplers::grey_referenced`]).
    /// Off always turns them off, even where the stock's presets turn them
    /// on. On, for a colour slide whose layers record the colours their
    /// dyes absorb ([`crate::couplers::crosstalk_applies`]), turns them on:
    /// with the presets' gammas when the presets turn them on for this
    /// stock (they are then grey-referenced strengths), otherwise with
    /// [`crate::couplers::grey_referenced_gammas`] from the film's own dyes.
    /// For other films on keeps what the presets say. Crosstalk development
    /// does nothing while grey-referenced couplers are on.
    pub fn develop_grey_referenced(&mut self, on: bool) -> Result<()> {
        let c = &mut self.couplers;
        if !on {
            c.grey_referenced = false;
        } else if crate::couplers::crosstalk_applies(&self.film) && !c.grey_referenced {
            c.set_gammas(crate::couplers::grey_referenced_gammas(&self.film)?);
            c.grey_referenced = true;
        }
        Ok(())
    }

    /// `debug.deactivate_spatial_effects`: no diffusion, halation, scatter, coupler
    /// spread, grain blurs or scanner sharpening.
    pub fn without_spatial_effects(mut self) -> Look {
        self.camera_diffusion_strength = 0.0;
        self.halation.active = false;
        self.halation.scatter_core_um = [0.0; 3];
        self.halation.scatter_tail_um = [0.0; 3];
        self.halation.halation_first_sigma_um = [0.0; 3];
        self.couplers.diffusion_size_um = 0.0;
        self.grain.blur = 0.0;
        self.grain.blur_dye_clouds_um = 0.0;
        self.grain.mult_usm_amount = 0.0;
        self.scanner.unsharp_mask = (0.0, 0.0);
        self
    }

    /// `debug.deactivate_stochastic_effects`: no grain.
    pub fn without_grain(mut self) -> Look {
        self.grain.active = false;
        self
    }
}
