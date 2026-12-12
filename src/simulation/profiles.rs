use std::collections::HashMap;

use rand::Rng;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PointValue {
    Real(f32),
    Boolean(bool),
    Unsigned(u32),
}

impl PointValue {
    pub fn as_f32(&self) -> Option<f32> {
        match self {
            PointValue::Real(v) => Some(*v),
            PointValue::Boolean(b) => Some(if *b { 1.0 } else { 0.0 }),
            PointValue::Unsigned(u) => Some(*u as f32),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProfileSpec {
    Constant {
        value: f32,
    },
    Sine {
        base: f32,
        amplitude: f32,
        period_secs: f32,
        #[serde(default)]
        phase_secs: f32,
    },
    OccupancyLinked {
        base: f32,
        peak_delta: f32,
        #[serde(default)]
        noise: f32,
    },
    TempControl {
        setpoint: f32,
        gain: f32,
        #[serde(default)]
        outside_influence: f32,
        #[serde(default)]
        noise: f32,
        #[serde(default)]
        initial: Option<f32>,
    },
    Integrator {
        rate_source: String,
        #[serde(default = "default_one")]
        scale: f32,
    },
    RandomWalk {
        base: f32,
        step: f32,
        min: f32,
        max: f32,
    },
    BinarySchedule {
        on_when_occupancy_gt: f32,
    },
    MultiState {
        states: Vec<u32>,
        change_every_secs: f32,
    },
    Ramp {
        start: f32,
        end: f32,
        period_secs: f32,
    },
    DerivedConstant {
        from: String,
    },
    ConstantBool {
        value: bool,
    },
    ConstantState {
        value: u32,
    },
}

fn default_one() -> f32 {
    1.0
}

/// Samples noise in `[-noise, noise)`, returning 0.0 instead of panicking when `noise` is non-positive.
fn sample_noise(rng: &mut impl rand::Rng, noise: f32) -> f32 {
    if noise > 0.0 {
        rng.gen_range(-noise..noise)
    } else {
        0.0
    }
}

#[derive(Debug, Clone)]
pub enum ProfileState {
    Constant(f32),
    ConstantBool(bool),
    ConstantState(u32),
    Sine {
        base: f32,
        amplitude: f32,
        period_secs: f32,
        phase_secs: f32,
    },
    OccupancyLinked {
        base: f32,
        peak_delta: f32,
        noise: f32,
    },
    TempControl {
        setpoint: f32,
        gain: f32,
        outside_influence: f32,
        noise: f32,
        current: f32,
    },
    Integrator {
        rate_source: String,
        scale: f32,
        accumulator: f32,
    },
    RandomWalk {
        step: f32,
        min: f32,
        max: f32,
        current: f32,
    },
    BinarySchedule {
        threshold: f32,
    },
    MultiState {
        states: Vec<u32>,
        change_every_secs: f32,
        idx: usize,
        elapsed: f32,
    },
    Ramp {
        start: f32,
        end: f32,
        period_secs: f32,
    },
    DerivedConstant {
        from: String,
    },
}

pub struct TickCtx<'a> {
    pub dt: f32,
    pub now_secs: f64,
    pub occupancy: f32,
    pub outside_temp: f32,
    pub siblings: &'a HashMap<String, f32>,
}

impl ProfileState {
    pub fn from_spec(spec: &ProfileSpec) -> Self {
        match spec {
            ProfileSpec::Constant { value } => ProfileState::Constant(*value),
            ProfileSpec::ConstantBool { value } => ProfileState::ConstantBool(*value),
            ProfileSpec::ConstantState { value } => ProfileState::ConstantState(*value),
            ProfileSpec::Sine {
                base,
                amplitude,
                period_secs,
                phase_secs,
            } => ProfileState::Sine {
                base: *base,
                amplitude: *amplitude,
                period_secs: *period_secs,
                phase_secs: *phase_secs,
            },
            ProfileSpec::OccupancyLinked {
                base,
                peak_delta,
                noise,
            } => ProfileState::OccupancyLinked {
                base: *base,
                peak_delta: *peak_delta,
                noise: *noise,
            },
            ProfileSpec::TempControl {
                setpoint,
                gain,
                outside_influence,
                noise,
                initial,
            } => ProfileState::TempControl {
                setpoint: *setpoint,
                gain: *gain,
                outside_influence: *outside_influence,
                noise: *noise,
                current: initial.unwrap_or(*setpoint),
            },
            ProfileSpec::Integrator { rate_source, scale } => ProfileState::Integrator {
                rate_source: rate_source.clone(),
                scale: *scale,
                accumulator: 0.0,
            },
            ProfileSpec::RandomWalk {
                base,
                step,
                min,
                max,
            } => ProfileState::RandomWalk {
                step: *step,
                min: *min,
                max: *max,
                current: base.clamp(*min, *max),
            },
            ProfileSpec::BinarySchedule {
                on_when_occupancy_gt,
            } => ProfileState::BinarySchedule {
                threshold: *on_when_occupancy_gt,
            },
            ProfileSpec::MultiState {
                states,
                change_every_secs,
            } => ProfileState::MultiState {
                states: states.clone(),
                change_every_secs: *change_every_secs,
                idx: 0,
                elapsed: 0.0,
            },
            ProfileSpec::Ramp {
                start,
                end,
                period_secs,
            } => ProfileState::Ramp {
                start: *start,
                end: *end,
                period_secs: *period_secs,
            },
            ProfileSpec::DerivedConstant { from } => {
                ProfileState::DerivedConstant { from: from.clone() }
            }
        }
    }

    pub fn initial_value(&self) -> PointValue {
        match self {
            ProfileState::Constant(v) => PointValue::Real(*v),
            ProfileState::ConstantBool(b) => PointValue::Boolean(*b),
            ProfileState::ConstantState(u) => PointValue::Unsigned(*u),
            ProfileState::Sine { base, .. } => PointValue::Real(*base),
            ProfileState::OccupancyLinked { base, .. } => PointValue::Real(*base),
            ProfileState::TempControl { current, .. } => PointValue::Real(*current),
            ProfileState::Integrator { accumulator, .. } => PointValue::Real(*accumulator),
            ProfileState::RandomWalk { current, .. } => PointValue::Real(*current),
            ProfileState::BinarySchedule { .. } => PointValue::Boolean(false),
            ProfileState::MultiState { states, .. } => {
                PointValue::Unsigned(states.first().copied().unwrap_or(1))
            }
            ProfileState::Ramp { start, .. } => PointValue::Real(*start),
            ProfileState::DerivedConstant { .. } => PointValue::Real(0.0),
        }
    }

    pub fn tick(&mut self, ctx: &TickCtx) -> PointValue {
        let mut rng = rand::thread_rng();
        match self {
            ProfileState::Constant(v) => PointValue::Real(*v),
            ProfileState::ConstantBool(b) => PointValue::Boolean(*b),
            ProfileState::ConstantState(u) => PointValue::Unsigned(*u),
            ProfileState::Sine {
                base,
                amplitude,
                period_secs,
                phase_secs,
            } => {
                let omega = std::f64::consts::TAU / (*period_secs as f64).max(1.0);
                let v = *base as f64
                    + (*amplitude as f64) * (omega * (ctx.now_secs + *phase_secs as f64)).sin();
                PointValue::Real(v as f32)
            }
            ProfileState::OccupancyLinked {
                base,
                peak_delta,
                noise,
            } => {
                let noise_v = sample_noise(&mut rng, *noise);
                PointValue::Real(*base + *peak_delta * ctx.occupancy + noise_v)
            }
            ProfileState::TempControl {
                setpoint,
                gain,
                outside_influence,
                noise,
                current,
            } => {
                let target = *setpoint + *outside_influence * (ctx.outside_temp - *setpoint);
                let target = target + ctx.occupancy * 0.5; // mild internal-gain drift
                let diff = target - *current;
                let noise_v = sample_noise(&mut rng, *noise);
                *current += diff * *gain * ctx.dt.max(0.001) + noise_v;
                PointValue::Real(*current)
            }
            ProfileState::Integrator {
                rate_source,
                scale,
                accumulator,
            } => {
                let rate = ctx.siblings.get(rate_source).copied().unwrap_or(0.0);
                *accumulator += rate * ctx.dt * *scale;
                PointValue::Real(*accumulator)
            }
            ProfileState::RandomWalk {
                step,
                min,
                max,
                current,
            } => {
                let delta = rng.gen_range(-*step..*step);
                *current = (*current + delta).clamp(*min, *max);
                PointValue::Real(*current)
            }
            ProfileState::BinarySchedule { threshold } => {
                PointValue::Boolean(ctx.occupancy > *threshold)
            }
            ProfileState::MultiState {
                states,
                change_every_secs,
                idx,
                elapsed,
            } => {
                *elapsed += ctx.dt;
                if *elapsed >= *change_every_secs && !states.is_empty() {
                    *elapsed = 0.0;
                    *idx = (*idx + 1) % states.len();
                }
                let v = states.get(*idx).copied().unwrap_or(1);
                PointValue::Unsigned(v)
            }
            ProfileState::Ramp {
                start,
                end,
                period_secs,
            } => {
                let p = (*period_secs as f64).max(1.0);
                let frac = ((ctx.now_secs % p) / p) as f32;
                PointValue::Real(*start + (*end - *start) * frac)
            }
            ProfileState::DerivedConstant { from } => {
                let v = ctx.siblings.get(from).copied().unwrap_or(0.0);
                PointValue::Real(v)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx<'a>(dt: f32, now_secs: f64, occupancy: f32, outside_temp: f32, siblings: &'a HashMap<String, f32>) -> TickCtx<'a> {
        TickCtx { dt, now_secs, occupancy, outside_temp, siblings }
    }

    #[test]
    fn point_value_as_f32_and_constant_profiles() {
        assert_eq!(PointValue::Real(2.5).as_f32(), Some(2.5));
        assert_eq!(PointValue::Boolean(true).as_f32(), Some(1.0));
        assert_eq!(PointValue::Boolean(false).as_f32(), Some(0.0));
        assert_eq!(PointValue::Unsigned(7).as_f32(), Some(7.0));

        let siblings = HashMap::new();
        let c = ctx(1.0, 0.0, 0.0, 25.0, &siblings);
        for (spec, expected) in [
            (ProfileSpec::Constant { value: 42.0 }, PointValue::Real(42.0)),
            (ProfileSpec::ConstantBool { value: true }, PointValue::Boolean(true)),
            (ProfileSpec::ConstantBool { value: false }, PointValue::Boolean(false)),
            (ProfileSpec::ConstantState { value: 7 }, PointValue::Unsigned(7)),
        ] {
            let mut state = ProfileState::from_spec(&spec);
            assert_eq!(state.initial_value(), expected);
            assert_eq!(state.tick(&c), expected);
        }
    }

    #[test]
    fn occupancy_linked_and_binary_schedule_respond_to_occupancy() {
        let siblings = HashMap::new();
        let mut occ = ProfileState::from_spec(&ProfileSpec::OccupancyLinked { base: 10.0, peak_delta: 100.0, noise: 0.0 });
        assert_eq!(occ.initial_value(), PointValue::Real(10.0));
        assert!((occ.tick(&ctx(1.0, 0.0, 1.0, 25.0, &siblings)).as_f32().unwrap() - 110.0).abs() < 1e-3);
        assert!((occ.tick(&ctx(1.0, 0.0, 0.0, 25.0, &siblings)).as_f32().unwrap() - 10.0).abs() < 1e-3);

        let mut noisy = ProfileState::from_spec(&ProfileSpec::OccupancyLinked { base: 10.0, peak_delta: 0.0, noise: 2.0 });
        for _ in 0..20 {
            let v = noisy.tick(&ctx(1.0, 0.0, 0.0, 25.0, &siblings)).as_f32().unwrap();
            assert!((8.0..=12.0).contains(&v), "noisy value out of band: {v}");
        }

        let mut bin = ProfileState::from_spec(&ProfileSpec::BinarySchedule { on_when_occupancy_gt: 0.1 });
        assert_eq!(bin.initial_value(), PointValue::Boolean(false));
        assert_eq!(bin.tick(&ctx(1.0, 0.0, 0.1, 25.0, &siblings)), PointValue::Boolean(false));
        assert_eq!(bin.tick(&ctx(1.0, 0.0, 0.5, 25.0, &siblings)), PointValue::Boolean(true));
    }

    #[test]
    fn temp_control_converges_with_outside_and_occupancy_influence() {
        let siblings = HashMap::new();
        let mut s = ProfileState::from_spec(&ProfileSpec::TempControl {
            setpoint: 22.0,
            gain: 0.5,
            outside_influence: 0.2,
            noise: 0.0,
            initial: Some(30.0),
        });
        assert_eq!(s.initial_value(), PointValue::Real(30.0));
        // Target = 22.0 + 0.2 * (32.0 - 22.0) + 1.0 * 0.5 = 24.5
        let mut last = 0.0;
        for _ in 0..30 {
            last = s.tick(&ctx(1.0, 0.0, 1.0, 32.0, &siblings)).as_f32().unwrap();
        }
        assert!((last - 24.5).abs() < 1e-3, "got {last}");

        let default_init = ProfileState::from_spec(&ProfileSpec::TempControl {
            setpoint: 21.0, gain: 0.1, outside_influence: 0.0, noise: 0.0, initial: None,
        });
        assert_eq!(default_init.initial_value(), PointValue::Real(21.0));
    }

    #[test]
    fn random_walk_clamps_initial_and_steps_to_bounds() {
        let siblings = HashMap::new();
        let mut s = ProfileState::from_spec(&ProfileSpec::RandomWalk { base: 150.0, step: 10.0, min: 0.0, max: 100.0 });
        assert_eq!(s.initial_value(), PointValue::Real(100.0));
        for _ in 0..200 {
            let v = s.tick(&ctx(1.0, 0.0, 0.0, 25.0, &siblings)).as_f32().unwrap();
            assert!((0.0..=100.0).contains(&v), "out of bounds: {v}");
        }
    }

    #[test]
    fn integrator_and_derived_constant_read_siblings_or_default_zero() {
        let mut integ = ProfileState::from_spec(&ProfileSpec::Integrator {
            rate_source: "power".into(),
            scale: 1.0 / 3600.0,
        });
        let empty = HashMap::new();
        assert_eq!(integ.initial_value(), PointValue::Real(0.0));
        assert_eq!(integ.tick(&ctx(1.0, 0.0, 0.0, 25.0, &empty)), PointValue::Real(0.0));

        let mut siblings = HashMap::from([("power".to_string(), 3600.0f32)]);
        let mut acc = 0.0;
        for _ in 0..10 {
            acc = integ.tick(&ctx(1.0, 0.0, 0.0, 25.0, &siblings)).as_f32().unwrap();
        }
        assert!((acc - 10.0).abs() < 1e-3);

        let mut derived = ProfileState::from_spec(&ProfileSpec::DerivedConstant { from: "co2".into() });
        assert_eq!(derived.initial_value(), PointValue::Real(0.0));
        assert_eq!(derived.tick(&ctx(1.0, 0.0, 0.0, 25.0, &siblings)), PointValue::Real(0.0));
        siblings.insert("co2".to_string(), 450.0);
        assert_eq!(derived.tick(&ctx(1.0, 0.0, 0.0, 25.0, &siblings)), PointValue::Real(450.0));
    }

    #[test]
    fn multi_state_cycles_wraps_and_handles_empty_states() {
        let siblings = HashMap::new();
        let mut s = ProfileState::from_spec(&ProfileSpec::MultiState { states: vec![1, 2, 3], change_every_secs: 2.0 });
        assert_eq!(s.initial_value(), PointValue::Unsigned(1));
        for exp in [1, 2, 2, 3, 3, 1] {
            assert_eq!(s.tick(&ctx(1.0, 0.0, 0.0, 25.0, &siblings)), PointValue::Unsigned(exp));
        }

        let mut empty = ProfileState::from_spec(&ProfileSpec::MultiState { states: vec![], change_every_secs: 1.0 });
        assert_eq!(empty.initial_value(), PointValue::Unsigned(1));
        assert_eq!(empty.tick(&ctx(2.0, 0.0, 0.0, 25.0, &siblings)), PointValue::Unsigned(1));
    }

    #[test]
    fn ramp_and_sine_follow_period_and_phase() {
        let siblings = HashMap::new();
        let mut ramp = ProfileState::from_spec(&ProfileSpec::Ramp { start: 10.0, end: 20.0, period_secs: 10.0 });
        assert_eq!(ramp.initial_value(), PointValue::Real(10.0));
        for (now, exp) in [(0.0, 10.0), (5.0, 15.0), (10.0, 10.0), (15.0, 15.0)] {
            let v = ramp.tick(&ctx(1.0, now, 0.0, 25.0, &siblings)).as_f32().unwrap();
            assert!((v - exp).abs() < 1e-3, "ramp t={now}: got {v}, expected {exp}");
        }

        let mut sine = ProfileState::from_spec(&ProfileSpec::Sine {
            base: 10.0, amplitude: 5.0, period_secs: 100.0, phase_secs: 25.0,
        });
        assert_eq!(sine.initial_value(), PointValue::Real(10.0));
        for (now, exp) in [(0.0, 15.0), (25.0, 10.0), (50.0, 5.0)] {
            let v = sine.tick(&ctx(1.0, now, 0.0, 25.0, &siblings)).as_f32().unwrap();
            assert!((v - exp).abs() < 1e-3, "sine t={now}: got {v}, expected {exp}");
        }
    }
}
