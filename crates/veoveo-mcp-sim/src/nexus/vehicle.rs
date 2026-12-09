//! The ground-vehicle ABI has scalar inputs and outputs and no host imports.
use super::model::{Compiled, effective};
use crate::api::vehicle::{PropertyAccess, PropertyValue};
use anyhow::{Result, ensure};
use wasmi::{Linker, Store, StoreLimits, StoreLimitsBuilder, TypedFunc};

const FUEL: u64 = 100_000;
pub(super) const MAX_MODULE_BYTES: usize = 512 * 1024;

type Drive = TypedFunc<(i32, f32, f32, f32, f32), f32>;
type Steer = TypedFunc<(i32, f32, f32, f32), f32>;

pub(super) struct Vehicle {
    store: Store<StoreLimits>,
    drive: Drive,
    steer: Steer,
    pub half_extents: [f32; 3],
    pub mass_kg: f32,
}

pub(super) struct Targets {
    pub traction_n: f32,
    pub torque_nm: f32,
}

impl Vehicle {
    pub fn admit(compiled: Compiled, requested: &[PropertyValue]) -> Result<Self> {
        let effective = effective(&compiled.info.descriptor, requested)?;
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
        let dimension = model.get_typed_func::<i32, f32>(&store, "vehicle_half_extent_m")?;
        let mass = model.get_typed_func::<(), f32>(&store, "vehicle_mass_kg")?;
        let drive = model.get_typed_func(&store, "vehicle_traction_n")?;
        let steer = model.get_typed_func(&store, "vehicle_yaw_torque_nm")?;
        ensure!(
            version.call(&mut store, ())? == 1,
            "vehicle ABI version is unsupported"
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
            for (property, effective) in compiled.info.descriptor.properties.iter().zip(effective) {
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
            drive,
            steer,
            half_extents,
            mass_kg,
        })
    }

    pub fn targets(&mut self, input: Motion) -> Result<Targets> {
        self.store.set_fuel(FUEL)?;
        let traction_n = self.drive.call(
            &mut self.store,
            (
                input.tick,
                input.dt_s,
                input.distance_m,
                input.forward_mps,
                input.cruise_mps,
            ),
        )?;
        let torque_nm = self.steer.call(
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
}

pub(super) struct Motion {
    pub tick: i32,
    pub dt_s: f32,
    pub distance_m: f32,
    pub forward_mps: f32,
    pub cruise_mps: f32,
    pub heading_error_rad: f32,
    pub yaw_rad_s: f32,
}
