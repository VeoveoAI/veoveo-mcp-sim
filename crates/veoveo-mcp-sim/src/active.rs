//! One hosted lifecycle for the selected ordinary mission capability.
use crate::{
    Mission, MissionError, MissionReport, MissionStatus,
    admission::{Inputs, PhysicalSpec},
    contract::*,
    motion::{MotionMission, MotionReport},
    training::{TrainingMission, TrainingReport},
};
use axionomy_engine::source::SourceFiles;
use axionomy_store::{Point, Store};
use serde::Serialize;
use std::path::Path;

pub(crate) enum ActiveMission {
    Navigation(Mission),
    Motion(MotionMission),
    Episode(Box<crate::episode::EpisodeMission>),
    Training(TrainingMission),
    Game(Box<crate::game::GameBatch>),
}
#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum MissionEvidence {
    Navigation(Box<MissionReport>),
    Motion(MotionReport),
    Episode(crate::episode::EpisodeReport),
    Training(TrainingReport),
    Game(Box<crate::game::GameBatchReport>),
}
impl MissionEvidence {
    pub fn status(&self) -> MissionStatus {
        match self {
            Self::Navigation(r) => r.status,
            Self::Motion(r) => r.status,
            Self::Episode(r) => r.status,
            Self::Training(r) => r.status,
            Self::Game(r) => r.status,
        }
    }
    pub fn recording(&self) -> (u64, Vec<(u64, [f64; 3])>) {
        match self {
            Self::Navigation(r) => (
                r.physics_dt_ns,
                r.observations
                    .iter()
                    .map(|o| (o.completed_physics_steps, o.position_m))
                    .collect(),
            ),
            Self::Episode(r) => (
                r.physics_dt_ns,
                r.observations
                    .iter()
                    .map(|o| (o.completed_physics_steps, o.position_m))
                    .collect(),
            ),
            Self::Training(_) | Self::Game(_) => (0, Vec::new()),
            Self::Motion(r) => (
                r.physics_dt_ns,
                r.observations
                    .iter()
                    .map(|o| (o.completed_physics_steps, o.position_m))
                    .collect(),
            ),
        }
    }
}
impl ActiveMission {
    pub fn create(
        files: &SourceFiles,
        store: Store,
        invocation: InvocationId,
        physical: &PhysicalSpec,
        inputs: &Inputs,
    ) -> Result<Self, MissionError> {
        match physical {
            PhysicalSpec::Pair(pair) => Ok(Self::Game(Box::new(crate::game::GameBatch::create(
                files,
                store,
                invocation,
                pair.world.clone(),
                PairParticipants {
                    red: pair
                        .evidence
                        .red
                        .selected_robot
                        .asset
                        .sha256
                        .as_str()
                        .into(),
                    blue: pair
                        .evidence
                        .blue
                        .selected_robot
                        .asset
                        .sha256
                        .as_str()
                        .into(),
                },
                PairParticipants {
                    red: pair.controllers.red.as_str().into(),
                    blue: pair.controllers.blue.as_str().into(),
                },
                PairParticipants {
                    red: pair.evidence.red.final_observation.clone(),
                    blue: pair.evidence.blue.final_observation.clone(),
                },
            )?))),
            PhysicalSpec::World(world) => match world.control_mode {
                ControlMode::WaypointNavigation => Ok(Self::Navigation(Mission::create(
                    files,
                    store,
                    invocation,
                    world.as_ref().clone(),
                )?)),
                ControlMode::BodyVelocity => Ok(Self::Motion(MotionMission::create(
                    files,
                    store,
                    invocation,
                    world.as_ref().clone(),
                )?)),
            },
            PhysicalSpec::Episode(spec) => {
                let relative = spec
                    .robot_asset
                    .strip_prefix(&spec.input_root)
                    .map_err(|_| MissionError::InvalidWorld("episode model escaped inputs"))?;
                let file = inputs
                    .files
                    .iter()
                    .find(|file| Path::new(&file.logical_path) == relative)
                    .ok_or(MissionError::InvalidWorld(
                        "episode model missing from admitted identities",
                    ))?;
                Ok(Self::Episode(Box::new(
                    crate::episode::EpisodeMission::create(
                        files,
                        store,
                        invocation,
                        spec.as_ref().clone(),
                        file.sha256.as_str().to_owned(),
                    )?,
                )))
            }
            PhysicalSpec::Training(spec) => {
                let relative = spec
                    .robot_asset_path
                    .strip_prefix(&spec.input_root)
                    .map_err(|_| {
                        MissionError::InvalidWorld("training robot escaped admitted inputs")
                    })?;
                let file = inputs
                    .files
                    .iter()
                    .find(|file| Path::new(&file.logical_path) == relative)
                    .ok_or(MissionError::InvalidWorld(
                        "training robot missing from admitted file identities",
                    ))?;
                Ok(Self::Training(TrainingMission::create(
                    files,
                    store,
                    invocation,
                    spec.clone(),
                    file.sha256.as_str().to_owned(),
                )?))
            }
        }
    }

    pub fn initialize(&self) -> WorkerInput {
        match self {
            Self::Navigation(m) => m.initialize(),
            Self::Motion(m) => m.initialize(),
            Self::Episode(m) => m.initialize(),
            Self::Training(m) => m.initialize(),
            Self::Game(m) => m.initialize(),
        }
    }
    pub fn ready(&mut self, reply: WorkerOutput) -> Result<(), MissionError> {
        match self {
            Self::Navigation(m) => m.ready(reply),
            Self::Motion(m) => m.ready(reply),
            Self::Episode(m) => m.ready(reply),
            Self::Training(m) => m.ready(reply),
            Self::Game(m) => m.ready(reply),
        }
    }
    pub fn request(&mut self, max: u64) -> Result<Option<WorkerInput>, MissionError> {
        match self {
            Self::Navigation(m) => m.request(max).map(Some),
            Self::Motion(m) => m.request(max).map(Some),
            Self::Episode(m) => m.request(max).map(Some),
            Self::Training(m) => m.request(max).map(Some),
            Self::Game(m) => m.request(max),
        }
    }
    pub fn accept(&mut self, reply: WorkerOutput) -> Result<Point, MissionError> {
        match self {
            Self::Navigation(m) => m.accept(reply),
            Self::Motion(m) => m.accept(reply),
            Self::Episode(m) => m.accept(reply),
            Self::Training(m) => m.accept(reply),
            Self::Game(m) => m.accept(reply),
        }
    }
    pub fn cancel_command(&self) -> Option<WorkerInput> {
        match self {
            Self::Navigation(m) => m.cancel_command(),
            Self::Motion(m) => m.cancel_command(),
            Self::Episode(m) => m.cancel_command(),
            Self::Training(m) => m.cancel_command(),
            Self::Game(m) => m.cancel_command(),
        }
    }
    pub fn presentation_command(&self) -> Result<Option<WorkerInput>, MissionError> {
        match self {
            Self::Game(m) => m.presentation_command(),
            _ => Ok(None),
        }
    }
    pub fn cancelled(&mut self) -> Result<Point, MissionError> {
        match self {
            Self::Navigation(m) => m.cancelled(),
            Self::Motion(m) => m.cancelled(),
            Self::Episode(m) => m.cancelled(),
            Self::Training(m) => m.cancelled(),
            Self::Game(m) => m.halt("cancelled"),
        }
    }
    pub fn interrupted(&mut self) -> Result<Point, MissionError> {
        match self {
            Self::Navigation(m) => m.interrupted(),
            Self::Motion(m) => m.interrupted(),
            Self::Episode(m) => m.interrupted(),
            Self::Training(m) => m.interrupted(),
            Self::Game(m) => m.halt("interrupted"),
        }
    }
    pub fn report(&self) -> Result<MissionEvidence, MissionError> {
        match self {
            Self::Navigation(m) => Ok(MissionEvidence::Navigation(Box::new(m.report()?))),
            Self::Motion(m) => Ok(MissionEvidence::Motion(m.report()?)),
            Self::Episode(m) => Ok(MissionEvidence::Episode(m.report()?)),
            Self::Training(m) => Ok(MissionEvidence::Training(m.report()?)),
            Self::Game(m) => Ok(MissionEvidence::Game(Box::new(m.report()?))),
        }
    }
    pub fn export_semantic_snapshot(&self, path: &Path) -> Result<Vec<u8>, MissionError> {
        match self {
            Self::Navigation(m) => m.export_semantic_snapshot(path),
            Self::Motion(m) => m.export(path),
            Self::Episode(m) => m.export(path),
            Self::Training(m) => m.export(path),
            Self::Game(m) => m.export(path),
        }
    }
}
