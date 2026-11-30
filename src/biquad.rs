// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mateus Rocha de Paula and the OxiGuitar contributors

//! Biquad filters (RBJ's Audio EQ Cookbook), shared by the SFZ sampler's
//! filters and the palm mute's damping.

/// A biquad's coefficients (RBJ's cookbook), normalised.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Coefficients {
    pub(crate) b0: f32,
    pub(crate) b1: f32,
    pub(crate) b2: f32,
    pub(crate) a1: f32,
    pub(crate) a2: f32,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Biquad {
    pub(crate) x1: f32,
    pub(crate) x2: f32,
    pub(crate) y1: f32,
    pub(crate) y2: f32,
}

impl Biquad {
    #[inline]
    pub(crate) fn run(&mut self, c: &Coefficients, x: f32) -> f32 {
        let y = c.b0 * x + c.b1 * self.x1 + c.b2 * self.x2 - c.a1 * self.y1 - c.a2 * self.y2;
        self.x2 = self.x1;
        self.x1 = x;
        self.y2 = self.y1;
        self.y1 = y;
        y
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Shape {
    LowPass1,
    HighPass1,
    LowPass,
    HighPass,
    BandPass,
    BandReject,
}

pub(crate) fn coefficients(shape: Shape, hz: f32, resonance_db: f32, rate: f32) -> Coefficients {
    let hz = hz.clamp(10.0, rate * 0.49);
    let w = std::f32::consts::TAU * hz / rate;
    let (sin, cos) = w.sin_cos();
    match shape {
        Shape::LowPass1 | Shape::HighPass1 => {
            // One pole, one zero (the bilinear transform).
            let k = (w / 2.0).tan();
            let n = 1.0 / (1.0 + k);
            if shape == Shape::LowPass1 {
                Coefficients {
                    b0: k * n,
                    b1: k * n,
                    b2: 0.0,
                    a1: (k - 1.0) * n,
                    a2: 0.0,
                }
            } else {
                Coefficients {
                    b0: n,
                    b1: -n,
                    b2: 0.0,
                    a1: (k - 1.0) * n,
                    a2: 0.0,
                }
            }
        }
        _ => {
            let q = std::f32::consts::FRAC_1_SQRT_2 * 10f32.powf(resonance_db.max(0.0) / 20.0);
            let alpha = sin / (2.0 * q);
            let a0 = 1.0 + alpha;
            let (b0, b1, b2) = match shape {
                Shape::LowPass => ((1.0 - cos) / 2.0, 1.0 - cos, (1.0 - cos) / 2.0),
                Shape::HighPass => ((1.0 + cos) / 2.0, -(1.0 + cos), (1.0 + cos) / 2.0),
                Shape::BandPass => (alpha, 0.0, -alpha),
                _ => (1.0, -2.0 * cos, 1.0),
            };
            Coefficients {
                b0: b0 / a0,
                b1: b1 / a0,
                b2: b2 / a0,
                a1: -2.0 * cos / a0,
                a2: (1.0 - alpha) / a0,
            }
        }
    }
}
