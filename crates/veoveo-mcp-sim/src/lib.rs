//! Native mission semantics and the private simulator's bounded wire contract.
//! The optional `server` feature hosts Bevy and Nexus simulations through the native SDK.

#[cfg(all(feature = "server", test))]
mod active;
pub mod contract;
#[cfg(feature = "server")]
mod definition;
#[cfg(feature = "engine")]
pub mod episode;
#[cfg(feature = "engine")]
pub mod game;
#[cfg(feature = "engine")]
pub mod mission;
#[cfg(feature = "engine")]
pub mod motion;
#[cfg(feature = "engine")]
mod program;
#[cfg(feature = "engine")]
pub mod source;
#[cfg(feature = "engine")]
pub mod training;

#[cfg(feature = "server")]
pub mod admission;
#[cfg(feature = "contract")]
pub mod api;
#[cfg(feature = "server")]
pub mod assets;
#[cfg(all(feature = "server", test))]
pub mod execution;
#[cfg(feature = "server")]
pub mod facts;
#[cfg(any(feature = "nexus-kernel", feature = "replay-web"))]
mod ground_query;
#[cfg(feature = "server")]
pub mod history;
#[cfg(feature = "server")]
pub mod mcp;
#[cfg(feature = "server")]
mod nexus;
#[cfg(feature = "server")]
mod package_skills;
#[cfg(feature = "nexus-kernel")]
pub mod physics_kernel;
#[cfg(feature = "server")]
mod playback;
#[cfg(feature = "server")]
mod prerequisite;
#[cfg(feature = "server")]
pub mod projects;
#[cfg(all(feature = "server", test))]
mod recording;
#[cfg(feature = "server")]
mod relationships;
#[cfg(feature = "replay-render")]
pub mod replay_viewer;

#[cfg(feature = "link-visuals")]
pub mod link_visuals;
#[cfg(feature = "server")]
mod retention;
#[cfg(feature = "server")]
pub mod runs;
#[cfg(feature = "server")]
pub mod server;
#[cfg(feature = "nexus-kernel")]
mod source_path;
#[cfg(feature = "server")]
pub mod work;

pub use contract::*;
#[cfg(feature = "engine")]
pub use mission::{Mission, MissionError, MissionReport, MissionStatus};

#[cfg(feature = "contract")]
pub fn server() -> veoveo_types::ServerSlug {
    veoveo_types::ServerSlug::parse("sim").expect("simulation server slug")
}

/// The unchanged evidence predicate, exposed only for explicit native-package fixtures.
#[doc(hidden)]
#[cfg(all(feature = "server", feature = "mission-fixtures"))]
pub use prerequisite::validate as validate_motion_evidence_fixture;
