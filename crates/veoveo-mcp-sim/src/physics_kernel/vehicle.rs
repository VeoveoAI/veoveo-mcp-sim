//! The ground-vehicle ABI has scalar inputs and outputs and no host imports.
use super::{
    assembly::GroundAssembly,
    model::{Compiled, effective},
};
use crate::api::vehicle::{
    AssemblyBindings, ObservationSource, PropertyAccess, PropertyValue, VehicleObservation,
};
use anyhow::{Result, bail, ensure};
use wasmi::{Linker, Store, StoreLimits, StoreLimitsBuilder, TypedFunc};

const FUEL: u64 = 100_000;
pub(crate) const MAX_MODULE_BYTES: usize = 512 * 1024;

type Drive = TypedFunc<(i32, f32, f32, f32, f32), f32>;
type Steer = TypedFunc<(i32, f32, f32, f32), f32>;

pub(crate) struct Vehicle {
    store: Store<StoreLimits>,
    controller: Controller,
    pub ground: Option<GroundAssembly>,
    pub half_extents: [f32; 3],
    pub mass_kg: f32,
}

enum Controller {
    Rover {
        drive: Drive,
        steer: Steer,
    },
    Assembly {
        bindings: Box<AssemblyBindings>,
        observe: TypedFunc<(i32, f32), i32>,
        step: TypedFunc<(i32, f32), i32>,
        target: TypedFunc<i32, f32>,
    },
}

pub(crate) struct Targets {
    pub traction_n: f32,
    pub torque_nm: f32,
}

impl Vehicle {
    pub fn admit(compiled: Compiled, requested: &[PropertyValue]) -> Result<Self> {
        let effective = effective(&compiled.info.descriptor, requested)?;
        Self::from_effective(compiled, &effective)
    }

    pub fn from_effective(compiled: Compiled, effective: &[PropertyValue]) -> Result<Self> {
        let properties = &compiled.info.descriptor.properties;
        ensure!(
            properties.len() == effective.len()
                && properties.iter().zip(effective).all(|(property, value)| {
                    property.key == value.key
                        && (property.min..=property.max).contains(&value.value)
                        && (property.access == PropertyAccess::Tunable
                            || property.default.to_bits() == value.value.to_bits())
                }),
            "effective vehicle properties differ from the module's descriptor"
        );
        let module = compiled.module;
        let engine = module.engine();
        let limits = StoreLimitsBuilder::new()
            .memory_size(2 * 1024 * 1024)
            .table_elements(128)
            .instances(1)
            .memories(1)
            .tables(1)
            .trap_on_grow_failure(true)
            .build();
        let mut store = Store::new(engine, limits);
        store.limiter(|limits| limits);
        store.set_fuel(FUEL)?;
        let model = Linker::new(engine).instantiate_and_start(&mut store, &module)?;
        let version = model.get_typed_func::<(), i32>(&store, "vehicle_abi_version")?;
        ensure!(
            version.call(&mut store, ())? == compiled.info.descriptor.abi_version as i32,
            "vehicle ABI export disagrees with its descriptor"
        );
        if !effective.is_empty() {
            let get = model.get_typed_func::<i32, f32>(&store, "vehicle_property")?;
            let set = if compiled
                .info
                .descriptor
                .properties
                .iter()
                .any(|property| property.access == PropertyAccess::Tunable)
            {
                Some(model.get_typed_func::<(i32, f32), i32>(&store, "vehicle_set_property")?)
            } else {
                None
            };
            for (property, effective) in properties.iter().zip(effective) {
                let slot = property.slot as i32;
                store.set_fuel(FUEL)?;
                if property.access == PropertyAccess::Tunable {
                    let accepted = set
                        .as_ref()
                        .expect("validated setter")
                        .call(&mut store, (slot, effective.value))?;
                    ensure!(
                        accepted == 1,
                        "model rejected its declared property {}",
                        property.key
                    );
                }
                ensure!(
                    get.call(&mut store, slot)?.to_bits() == effective.value.to_bits(),
                    "model did not apply its declared property {}",
                    property.key
                );
            }
        }
        store.set_fuel(FUEL)?;
        if let Some(ground) = compiled.ground {
            let bindings = compiled
                .info
                .descriptor
                .assembly
                .expect("validated assembly");
            return Ok(Self {
                controller: Controller::Assembly {
                    bindings: Box::new(bindings),
                    observe: model.get_typed_func(&store, "vehicle_set_observation")?,
                    step: model.get_typed_func(&store, "vehicle_step")?,
                    target: model.get_typed_func(&store, "vehicle_motor_target_rad_s")?,
                },
                store,
                half_extents: ground.root_extents(),
                mass_kg: ground.mass_kg,
                ground: Some(ground),
            });
        }
        let dimension = model.get_typed_func::<i32, f32>(&store, "vehicle_half_extent_m")?;
        let mass = model.get_typed_func::<(), f32>(&store, "vehicle_mass_kg")?;
        let drive = model.get_typed_func(&store, "vehicle_traction_n")?;
        let steer = model.get_typed_func(&store, "vehicle_yaw_torque_nm")?;
        let mut half_extents = [0.0; 3];
        for (axis, extent) in half_extents.iter_mut().enumerate() {
            *extent = dimension.call(&mut store, axis as i32)?;
            ensure!(
                (0.10..=2.0).contains(extent),
                "vehicle chassis dimensions are outside the supported bounds"
            );
        }
        let mass_kg = mass.call(&mut store, ())?;
        ensure!(
            (2.0..=100.0).contains(&mass_kg),
            "vehicle mass is outside the supported bounds"
        );
        Ok(Self {
            store,
            controller: Controller::Rover { drive, steer },
            ground: None,
            half_extents,
            mass_kg,
        })
    }

    pub fn targets(&mut self, input: Motion) -> Result<Targets> {
        let Controller::Rover { drive, steer } = &self.controller else {
            bail!("chassis wrench requested from a joint motor controller");
        };
        self.store.set_fuel(FUEL)?;
        let traction_n = drive.call(
            &mut self.store,
            (
                input.tick,
                input.dt_s,
                input.distance_m,
                input.forward_mps,
                input.cruise_mps,
            ),
        )?;
        let torque_nm = steer.call(
            &mut self.store,
            (
                input.tick,
                input.dt_s,
                input.heading_error_rad,
                input.yaw_rad_s,
            ),
        )?;
        let max_traction = 8.0 * self.mass_kg;
        let max_torque = 10.0 * self.mass_kg;
        ensure!(
            (-max_traction..=max_traction).contains(&traction_n)
                && (-max_torque..=max_torque).contains(&torque_nm),
            "vehicle returned an effort outside the supported envelope"
        );
        Ok(Targets {
            traction_n,
            torque_nm,
        })
    }

    pub fn assembly_bindings(&self) -> Option<&AssemblyBindings> {
        match &self.controller {
            Controller::Rover { .. } => None,
            Controller::Assembly { bindings, .. } => Some(bindings),
        }
    }

    pub fn motor_targets(
        &mut self,
        motion: Motion,
        joint_read: impl Fn(&str) -> Result<(f32, f32)>,
    ) -> Result<Vec<f32>> {
        let Controller::Assembly {
            bindings,
            observe,
            step,
            target,
        } = &self.controller
        else {
            bail!("joint motor targets requested from a chassis wrench controller");
        };
        self.store.set_fuel(FUEL)?;
        for observation in &bindings.observations {
            let value = match &observation.source {
                ObservationSource::Route { measure } => motion.measure(*measure),
                ObservationSource::JointAngleRadians { joint } => joint_read(joint)?.0,
                ObservationSource::JointVelocityRadiansPerSecond { joint } => joint_read(joint)?.1,
            };
            ensure!(
                value.is_finite()
                    && observe.call(&mut self.store, (observation.slot as i32, value))? == 1,
                "assembly guest rejected a measured observation"
            );
        }
        ensure!(
            step.call(&mut self.store, (motion.tick, motion.dt_s))? == 1,
            "assembly guest refused its controller step"
        );
        bindings
            .motors
            .iter()
            .map(|motor| {
                let value = target.call(&mut self.store, motor.slot as i32)?;
                ensure!(
                    (-motor.max_velocity_rad_s..=motor.max_velocity_rad_s).contains(&value),
                    "assembly guest returned a velocity outside its motor limits"
                );
                Ok(value)
            })
            .collect()
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Motion {
    pub tick: i32,
    pub dt_s: f32,
    pub distance_m: f32,
    pub forward_mps: f32,
    pub cruise_mps: f32,
    pub heading_error_rad: f32,
    pub yaw_rad_s: f32,
}

impl Motion {
    fn measure(self, observation: VehicleObservation) -> f32 {
        match observation {
            VehicleObservation::Tick => self.tick as f32,
            VehicleObservation::StepSeconds => self.dt_s,
            VehicleObservation::DistanceMetres => self.distance_m,
            VehicleObservation::ForwardMetresPerSecond => self.forward_mps,
            VehicleObservation::CruiseMetresPerSecond => self.cruise_mps,
            VehicleObservation::HeadingErrorRadians => self.heading_error_rad,
            VehicleObservation::YawRadiansPerSecond => self.yaw_rad_s,
        }
    }
}
