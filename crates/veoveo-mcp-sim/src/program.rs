//! Native project-owned Rhai request/observation semantics, independent of a physics capability.
use crate::{InvocationId, MissionError, MissionStatus};
use axionomy::{Quantity, paths};
use axionomy_engine::{Engine, PackagePath, ScriptPath, ScriptState, Version, source};
use axionomy_store::{Point, RefPath, Store};
use serde::Serialize;
use std::path::Path;

pub(crate) struct Program {
    engine: Engine,
    package: PackagePath,
    script: ScriptPath,
    version: Version,
    live: RefPath,
    seed: u64,
}

impl Program {
    pub fn create(
        files: &source::SourceFiles,
        store: Store,
        invocation: InvocationId,
        seed: u64,
    ) -> Result<Self, MissionError> {
        let built = source::build(files)?;
        built.export(&store)?;
        let package = built.name;
        let script = package
            .as_str()
            .parse()
            .map_err(|_| MissionError::UnsupportedRequest)?;
        let engine = Engine::new(store)?;
        let start: RefPath = format!("{package}/start")
            .parse()
            .map_err(|_| MissionError::UnsupportedRequest)?;
        let at = engine.referred(&start)?;
        let live: RefPath = format!("{package}/live/{}", invocation.0.simple())
            .parse()
            .map_err(|_| MissionError::UnsupportedRequest)?;
        engine.refer(&live, at)?;
        Ok(Self {
            engine,
            package,
            script,
            version: built.version,
            live,
            seed,
        })
    }

    pub fn point(&self) -> Result<Point, MissionError> {
        Ok(self.engine.referred(&self.live)?)
    }

    fn state(&self) -> Result<ScriptState, MissionError> {
        Ok(ScriptState::new(
            self.engine.reach(self.point()?)?.state.economy.clone(),
        ))
    }

    pub fn status(&self) -> Result<MissionStatus, MissionError> {
        let status: rhai::ImmutableString =
            self.engine.call(&self.script, "status", (self.state()?,))?;
        match status.as_str() {
            "ready" => Ok(MissionStatus::Ready),
            "pending" => Ok(MissionStatus::Pending),
            "completed" => Ok(MissionStatus::Completed),
            "failed" => Ok(MissionStatus::Failed),
            "cancelled" => Ok(MissionStatus::Cancelled),
            "interrupted" => Ok(MissionStatus::Interrupted),
            _ => Err(MissionError::UnsupportedRequest),
        }
    }

    pub fn proposal(&self) -> Result<paths::Exchange, MissionError> {
        if self.status()? != MissionStatus::Ready {
            return Err(MissionError::Terminal);
        }
        let proposal: paths::Exchange = self.engine.call(
            &self.script,
            "request",
            (self.state()?, axionomy_engine::Random::new(self.seed)),
        )?;
        if proposal.units() != Quantity::new(1) {
            return Err(MissionError::UnsupportedRequest);
        }
        Ok(proposal)
    }

    pub fn command<T: for<'de> serde::Deserialize<'de>>(
        &self,
        action: &str,
    ) -> Result<T, MissionError> {
        let command: rhai::Map = self
            .engine
            .call(&self.script, "command", (action.to_owned(),))?;
        rhai::serde::from_dynamic(&rhai::Dynamic::from_map(command)).map_err(|_| {
            MissionError::InvalidWorld(
                "native command does not match the bounded worker capability",
            )
        })
    }

    pub fn commit(
        &self,
        expected: Point,
        exchange: paths::Exchange,
    ) -> Result<Point, MissionError> {
        if self.point()? != expected {
            return Err(MissionError::SemanticFence);
        }
        let point = self.engine.apply(expected, &[exchange])?;
        self.engine.advance(&self.live, expected, point)?;
        Ok(point)
    }

    pub fn observation<T: Serialize>(
        &self,
        action: &str,
        measurement: &T,
    ) -> Result<paths::Exchange, MissionError> {
        let measurement = rhai::serde::to_dynamic(measurement).map_err(|_| {
            MissionError::InvalidObservation("measurement cannot enter the native script host")
        })?;
        Ok(self
            .engine
            .call(&self.script, "observe", (action.to_owned(), measurement))?)
    }

    pub fn halt(&self, reason: &str) -> Result<Point, MissionError> {
        if !matches!(
            self.status()?,
            MissionStatus::Ready | MissionStatus::Pending
        ) {
            return Err(MissionError::Terminal);
        }
        let expected = self.point()?;
        let exchange: paths::Exchange =
            self.engine
                .call(&self.script, "halt", (self.state()?, reason.to_owned()))?;
        self.commit(expected, exchange)
    }

    pub fn iterations(&self) -> Result<Quantity, MissionError> {
        Ok(self
            .engine
            .call(&self.script, "iterations", (self.state()?,))?)
    }

    pub fn physics_steps(&self) -> Result<Quantity, MissionError> {
        Ok(self.engine.call(&self.script, "steps", (self.state()?,))?)
    }

    pub fn export(&self, destination: &Path) -> Result<Vec<u8>, MissionError> {
        if destination.exists() {
            return Err(MissionError::ExistingSnapshot);
        }
        let store = Store::open(destination)?;
        self.engine.export(
            &self.package,
            self.version,
            self.engine.named_under(&self.package)?,
            &store,
        )?;
        drop(store);
        Ok(std::fs::read(destination)?)
    }
}
