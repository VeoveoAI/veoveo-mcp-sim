//! Source of the next physical sample. Sim owns the same rule/receipt path for either location.
use super::{
    super::browser::{Failure, Phase, Session, VehicleModule},
    *,
};
use crate::{
    api::{ground::GroundGrid, live::PoseObservation},
    physics_kernel::{
        Control, VehicleConfig,
        measurements::{Evidence, Verifier},
    },
};
use serde::Serialize;

pub(super) enum Solver {
    Background(Box<PhysicalWorld>),
    Browser {
        session: Box<Session>,
        verifier: Verifier,
    },
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum ServerMessage<'a> {
    Open {
        run: veoveo_types::TaskId,
        vehicles: &'a [VehicleModule],
        #[serde(skip_serializing_if = "Option::is_none")]
        ground: Option<&'a GroundGrid>,
    },
    Step {
        tick: u32,
        controls: &'a [Control],
    },
    Retaining {
        controls: &'a [Control],
    },
}

impl Solver {
    pub(super) fn browser(
        mut session: Session,
        configs: &[VehicleConfig],
        rovers: &mut [crate::physics_kernel::vehicle::Vehicle],
        modules: &[VehicleModule],
        ground: Option<&GroundGrid>,
    ) -> Result<(Self, Vec<crate::api::live::ObservedVehicle>, Evidence)> {
        let (mut verifier, layout) = Verifier::prepare(configs, rovers, ground.cloned())?;
        session
            .send(&ServerMessage::Open {
                run: session.run(),
                vehicles: modules,
                ground,
            })
            .map_err(|code| Failure::new(Phase::World, code, Some(0)))?;
        let evidence = session.measured(0, &mut verifier)?;
        Ok((
            Self::Browser {
                session: Box::new(session),
                verifier,
            },
            layout,
            evidence,
        ))
    }

    pub(super) fn submit(&mut self, tick: u32, controls: &[Control]) -> Result<()> {
        match self {
            Self::Background(world) => {
                world.apply_controls(controls)?;
                world.submit_step(tick)
            }
            Self::Browser { session, .. } => session
                .send(&ServerMessage::Step { tick, controls })
                .map_err(|code| Failure::new(Phase::StepMeasurement, code, Some(tick)).into()),
        }
    }

    pub(super) fn measure(&mut self, tick: u32) -> Result<Evidence> {
        match self {
            Self::Background(world) => {
                let frame = pollster::block_on(world.collect_step())?;
                Ok(Self::background_evidence(world, frame))
            }
            Self::Browser { session, verifier } => session.measured(tick, verifier),
        }
    }

    pub(super) fn background_evidence(world: &PhysicalWorld, frame: ObservationFrame) -> Evidence {
        Evidence {
            frame,
            measured: world
                .vehicles
                .iter()
                .map(|vehicle| vehicle.observation_pose())
                .collect(),
            grounded: world
                .vehicles
                .iter()
                .map(|vehicle| vehicle.grounded())
                .collect(),
        }
    }

    pub(super) fn into_browser(self, controls: &[Control]) -> Option<Session> {
        if let Self::Browser { mut session, .. } = self {
            let _ = session.send(&ServerMessage::Retaining { controls });
            Some(*session)
        } else {
            None
        }
    }

    #[cfg(test)]
    pub(super) fn background_world(&self) -> &PhysicalWorld {
        match self {
            Self::Background(world) => world,
            Self::Browser { .. } => panic!("the fixture uses a native solver"),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct MeasuredArrival<'a> {
    pose: &'a PoseObservation,
    distance_m: f32,
    speed_mps: f32,
    settled_ticks: u32,
    grounded: bool,
}

pub(super) struct RoverState {
    pub(super) layout: crate::api::live::ObservedVehicle,
    measured_pose: PoseObservation,
    grounded: bool,
    pub(super) settled: u32,
    settle_ticks: u32,
    arrival_radius_m: f32,
}

impl RoverState {
    pub(super) fn new(
        config: &VehicleConfig,
        layout: crate::api::live::ObservedVehicle,
        measured_pose: PoseObservation,
        grounded: bool,
    ) -> Self {
        Self {
            layout,
            measured_pose,
            grounded,
            settled: 0,
            settle_ticks: config.settle_ticks,
            arrival_radius_m: config.arrival_radius_m,
        }
    }

    pub(super) fn measure(&mut self, measured_pose: PoseObservation, grounded: bool) {
        self.measured_pose = measured_pose;
        self.grounded = grounded;
    }

    pub(super) fn measurement(&self) -> MeasuredArrival<'_> {
        MeasuredArrival {
            pose: &self.measured_pose,
            distance_m: self.distance(),
            speed_mps: self.observation_speed(),
            settled_ticks: self.settled,
            grounded: self.grounded,
        }
    }

    pub(super) fn distance(&self) -> f32 {
        let [x, _, z] = self.measured_pose.translation_m;
        let [dest_x, dest_z] = self.layout.destination_xz_m;
        nexus3d::rbd::math::Vec3::new(dest_x - x, 0.0, dest_z - z).length()
    }

    pub(super) fn observation_speed(&self) -> f32 {
        nexus3d::rbd::math::Vec3::from_array(self.measured_pose.velocity_mps).length()
    }

    pub(super) fn steps_until_possible_observation(&self) -> Option<u32> {
        self.layout
            .observed_tick
            .is_none()
            .then(|| self.settle_ticks.saturating_sub(self.settled).max(1))
    }

    pub(super) fn may_observe(&mut self, rules: &Rules) -> Result<bool> {
        let distance = self.distance();
        let speed = self.observation_speed();
        if distance <= self.arrival_radius_m
            && speed <= crate::physics_kernel::MAX_SETTLED_SPEED_MPS
            && self.grounded
        {
            self.settled += 1;
        } else {
            self.settled = 0;
        }
        Ok(self.settled >= self.settle_ticks && rules.qualifies(distance, speed, self.settled)?)
    }
}
