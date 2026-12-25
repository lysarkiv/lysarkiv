// SPDX-License-Identifier: GPL-3.0-only
// film-model: a Rust port of spektrafilm by Andrea Volpato.
//! The neutral print filter solver (`runtime/print_balance.py`,
//! `solve_neutral_filter_shifts`): the enlarger's M and Y filter shifts that
//! print mid-grey neutral, for a film and paper pair without filter values
//! in the table.
//!
//! As in Python: mid-grey (0.184 in the input space) goes through the
//! model with linear output and no output gamut compression, and a
//! Levenberg-Marquardt search with forward-difference derivatives drives
//! `[(R - G) / G, (B - G) / G]` to zero from the current shifts, with at
//! most 40 model evaluations (derivative evaluations included). Unlike
//! Python, grain and the spatial effects are off for the search: on a flat
//! grey they change nothing but the noise.

use crate::colour::Encoding;
use crate::error::{Error, Result};
use crate::look::{Look, Output};
use crate::plan::{Plan, enlarger_light};
use crate::spectral::EnlargerFilters;

/// spektrafilm's mid-grey.
pub const MIDGRAY: f64 = 0.184;
/// spektrafilm's evaluation budget.
pub const MAX_EVALUATIONS: usize = 40;

/// The solver's result.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NeutralShifts {
    pub m_filter_shift: f64,
    pub y_filter_shift: f64,
    /// `[(R - G) / G, (B - G) / G]` of mid-grey at the result.
    pub residual: [f64; 2],
    pub evaluations: usize,
}

struct Problem<'a> {
    look: Look,
    plan: Plan,
    filters: &'a EnlargerFilters,
    evaluations: usize,
}

impl Problem<'_> {
    fn residual(&mut self, x: [f64; 2]) -> Result<[f64; 2]> {
        self.evaluations += 1;
        self.look.enlarger.m_filter_shift = x[0];
        self.look.enlarger.y_filter_shift = x[1];
        let light = enlarger_light(&self.look.enlarger, self.filters)?;
        let print = self.plan.print.as_mut().expect("a print look");
        print.relight(light);
        let rgb = self.plan.pixel([MIDGRAY; 3]);
        let g = rgb[1].max(1e-6);
        Ok([(rgb[0] - rgb[1]) / g, (rgb[2] - rgb[1]) / g])
    }
}

fn norm2(r: [f64; 2]) -> f64 {
    r[0] * r[0] + r[1] * r[1]
}

impl Look {
    /// Solves the neutral filter shifts for this look's film, paper and
    /// enlarger, starting from its current shifts. Apply the result to
    /// `enlarger.m_filter_shift` and `enlarger.y_filter_shift`.
    pub fn solve_neutral_filter_shifts(
        &self,
        table: &crate::data::table::SpectralTable,
        filters: &EnlargerFilters,
    ) -> Result<NeutralShifts> {
        if matches!(self.output, Output::Scan) {
            return Err(Error::parameter(
                "the neutral filter solver needs a print look",
            ));
        }
        let mut look = self.clone().without_spatial_effects().without_grain();
        look.output_gamut = None;
        look.encoding = Encoding::Linear;
        let plan = look.plan(table, filters)?;
        let mut p = Problem {
            look,
            plan,
            filters,
            evaluations: 0,
        };

        let mut x = [self.enlarger.m_filter_shift, self.enlarger.y_filter_shift];
        let mut r = p.residual(x)?;
        let mut lambda = 1e-3;
        while p.evaluations + 3 <= MAX_EVALUATIONS && norm2(r) > 1e-26 {
            // Forward-difference Jacobian, MINPACK's step.
            let mut jac = [[0.0; 2]; 2];
            for k in 0..2 {
                let h = f64::EPSILON.sqrt() * x[k].abs().max(1.0);
                let mut xh = x;
                xh[k] += h;
                let rh = p.residual(xh)?;
                for i in 0..2 {
                    jac[i][k] = (rh[i] - r[i]) / h;
                }
            }
            let jtj = |a: usize, b: usize| jac[0][a] * jac[0][b] + jac[1][a] * jac[1][b];
            let jtr = [
                -(jac[0][0] * r[0] + jac[1][0] * r[1]),
                -(jac[0][1] * r[0] + jac[1][1] * r[1]),
            ];
            let mut accepted = false;
            while p.evaluations < MAX_EVALUATIONS {
                let (a, d, b) = (
                    jtj(0, 0) * (1.0 + lambda),
                    jtj(1, 1) * (1.0 + lambda),
                    jtj(0, 1),
                );
                let det = a * d - b * b;
                if !(det.is_finite() && det.abs() > 1e-300) {
                    break;
                }
                let step = [
                    (d * jtr[0] - b * jtr[1]) / det,
                    (a * jtr[1] - b * jtr[0]) / det,
                ];
                let xn = [x[0] + step[0], x[1] + step[1]];
                let rn = p.residual(xn)?;
                if norm2(rn).is_finite() && norm2(rn) < norm2(r) {
                    x = xn;
                    r = rn;
                    lambda = (lambda * 0.1).max(1e-12);
                    accepted = true;
                    break;
                }
                lambda *= 10.0;
            }
            if !accepted {
                break;
            }
        }
        Ok(NeutralShifts {
            m_filter_shift: x[0],
            y_filter_shift: x[1],
            residual: r,
            evaluations: p.evaluations,
        })
    }
}
