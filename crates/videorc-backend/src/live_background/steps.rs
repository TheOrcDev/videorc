//! Backgrounds that draw a list of steps: Canyon, Cloudbank and Frost.
//!
//! Each step is one full-screen pass into its own half-float picture, which
//! later steps read, and the last one draws the live frame. A **kept** step
//! never changes with time (the light in a canyon, the shape of a cloud, the
//! fibres of a paper), so it is drawn once, with the first frame, and again
//! only when its pictures were made anew: another background, look or size.
//! That is what makes these three affordable: a frame reads what would take
//! many times its budget to work out.
//!
//! Every renderer runs this same list; the desktop gets it in the render JSON.

use super::glsl::LivePass;
use crate::protocol::LiveBackgroundId;

/// The map Canyon's light is worked out in: both walls beside each other.
pub const CANYON_LIGHT: (u32, u32) = (192, 96);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepSize {
    /// The same at every output.
    Fixed(u32, u32),
    /// The background's internal size.
    View,
    /// A quarter of it on each side.
    Quarter,
}

impl StepSize {
    pub fn of(self, view: (u32, u32)) -> (u32, u32) {
        let quarter = |side: u32| ((f64::from(side) / 4.0).round() as u32).max(1);
        match self {
            Self::Fixed(width, height) => (width, height),
            Self::View => view,
            Self::Quarter => (quarter(view.0), quarter(view.1)),
        }
    }
}

/// One pass into a picture of its own: RGBA16F, sampled linearly, clamped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step {
    pub pass: LivePass,
    pub size: StepSize,
    /// Drawn once and kept.
    pub kept: bool,
    /// The earlier steps it samples as `t0` and `t1`.
    pub reads: &'static [usize],
}

/// What a background draws: its steps, then the live frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StepPlan {
    pub steps: &'static [Step],
    pub last: LivePass,
    /// The steps the last pass samples as `t0` and `t1`.
    pub reads: &'static [usize],
}

const fn kept(pass: LivePass, size: StepSize, reads: &'static [usize]) -> Step {
    Step {
        pass,
        size,
        kept: true,
        reads,
    }
}

const LIGHT: StepSize = StepSize::Fixed(CANYON_LIGHT.0, CANYON_LIGHT.1);

const CANYON: StepPlan = StepPlan {
    steps: &[
        // The light from the sky, then twice from wall to wall.
        kept(LivePass::CanyonFirst, LIGHT, &[]),
        kept(LivePass::CanyonBounce, LIGHT, &[0]),
        kept(LivePass::CanyonBounce, LIGHT, &[1]),
        kept(LivePass::CanyonWalls, StepSize::Fixed(512, 768), &[2]),
        Step {
            pass: LivePass::CanyonShape,
            size: StepSize::Quarter,
            kept: false,
            reads: &[3],
        },
    ],
    last: LivePass::Canyon,
    reads: &[3, 4],
};

const CLOUDBANK: StepPlan = StepPlan {
    steps: &[
        kept(LivePass::CloudbankBump, StepSize::Fixed(512, 512), &[]),
        kept(LivePass::CloudbankMass, StepSize::Fixed(512, 256), &[0]),
        kept(
            LivePass::CloudbankVolume,
            StepSize::Fixed(1536, 512),
            &[1, 0],
        ),
        // How deep the cloud hangs, as seen from the left, the middle and the
        // right: a frame looks that up in place of walking through the cloud.
        kept(LivePass::CloudbankRoof, StepSize::Fixed(3072, 768), &[2]),
        Step {
            pass: LivePass::CloudbankShape,
            size: StepSize::Quarter,
            kept: false,
            reads: &[3],
        },
        Step {
            pass: LivePass::CloudbankLook,
            size: StepSize::View,
            kept: false,
            reads: &[3, 4],
        },
    ],
    last: LivePass::Cloudbank,
    reads: &[5],
};

const FROST: StepPlan = StepPlan {
    steps: &[
        kept(LivePass::FrostPaper, StepSize::View, &[]),
        kept(LivePass::FrostFingers, StepSize::Fixed(768, 656), &[0]),
    ],
    last: LivePass::Frost,
    reads: &[0, 1],
};

/// The background's steps, `None` for one a renderer draws by its own code.
pub fn step_plan(id: LiveBackgroundId) -> Option<&'static StepPlan> {
    match id {
        LiveBackgroundId::Canyon => Some(&CANYON),
        LiveBackgroundId::Cloudbank => Some(&CLOUDBANK),
        LiveBackgroundId::Frost => Some(&FROST),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live_background::ALL_LIVE_BACKGROUNDS;
    use crate::live_background::glsl::passes;

    #[test]
    fn steps_read_only_earlier_ones_and_a_kept_one_only_kept_ones() {
        for id in ALL_LIVE_BACKGROUNDS {
            let Some(plan) = step_plan(id) else { continue };
            for (index, step) in plan.steps.iter().enumerate() {
                assert!(step.reads.len() <= 2, "{id:?} {index}");
                for read in step.reads {
                    assert!(*read < index, "{id:?} {index}");
                    assert!(!step.kept || plan.steps[*read].kept, "{id:?} {index}");
                }
            }
            assert!(plan.reads.len() <= 2, "{id:?}");
            assert!(plan.reads.iter().all(|read| *read < plan.steps.len()));
        }
    }

    #[test]
    fn a_plan_draws_exactly_its_background_s_passes() {
        for id in ALL_LIVE_BACKGROUNDS {
            let Some(plan) = step_plan(id) else { continue };
            let mut drawn: Vec<_> = plan.steps.iter().map(|step| step.pass).collect();
            drawn.dedup();
            drawn.push(plan.last);
            assert_eq!(drawn, passes(id), "{id:?}");
        }
    }

    #[test]
    fn sizes_follow_the_view() {
        assert_eq!(StepSize::Fixed(192, 96).of((1280, 720)), (192, 96));
        assert_eq!(StepSize::View.of((1280, 720)), (1280, 720));
        assert_eq!(StepSize::Quarter.of((1280, 720)), (320, 180));
        assert_eq!(StepSize::Quarter.of((1, 1)), (1, 1));
    }
}
