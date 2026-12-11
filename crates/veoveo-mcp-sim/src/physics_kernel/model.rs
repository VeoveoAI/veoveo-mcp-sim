//! Static and bounded model preparation shared by the two execution locations.
use super::{assembly, vehicle};
use crate::api::vehicle::{
    ModelDescriptor, ModelSkillReference, PropertyAccess, PropertyValue, VehicleControl,
    VehicleModel, VehicleObservation,
};
use anyhow::{Context, Result, ensure};
use sha2::{Digest as _, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use wasmi::{Config, Engine as WasmEngine, ExternType, Module, ValType};

const SECTION: &str = "ai.veoveo.vehicle";
const MAX_DESCRIPTOR_BYTES: usize = 32 * 1024;
pub(crate) const MAX_PROPERTIES: usize = 32;

pub(crate) struct Compiled {
    pub info: VehicleModel,
    pub module: Module,
    pub ground: Option<assembly::GroundAssembly>,
}

pub(crate) fn compile(bytes: &[u8]) -> Result<Compiled> {
    ensure!(
        bytes.starts_with(b"\0asm") && bytes.len() <= vehicle::MAX_MODULE_BYTES,
        "vehicle must be a bounded binary WebAssembly module"
    );
    let mut config = Config::default();
    config
        .consume_fuel(true)
        .allow_start_fn(false)
        .set_max_recursion_depth(32)
        .set_max_stack_height(128 * 1024);
    let engine = WasmEngine::new(&config);
    let module = Module::new(&engine, bytes)?;
    ensure!(
        module.imports().next().is_none(),
        "vehicle modules cannot import host functions or data"
    );
    let mut sections = module
        .custom_sections()
        .filter(|section| section.name() == SECTION);
    let section = sections
        .next()
        .context("vehicle module is missing its descriptor")?;
    ensure!(
        section.data().len() <= MAX_DESCRIPTOR_BYTES && sections.next().is_none(),
        "vehicle module must have one bounded descriptor"
    );
    let descriptor: ModelDescriptor = serde_json::from_slice(section.data())
        .map_err(|_| anyhow::anyhow!("vehicle descriptor is malformed"))?;
    check_descriptor(&descriptor, &module)?;
    let ground = descriptor
        .assembly
        .as_ref()
        .map(|bindings| {
            let mut sections = module
                .custom_sections()
                .filter(|section| section.name() == assembly::SECTION);
            let section = sections
                .next()
                .context("vehicle is missing its URDF section")?;
            ensure!(
                sections.next().is_none(),
                "vehicle has multiple URDF sections"
            );
            assembly::parse(section.data(), bindings)
        })
        .transpose()?;
    let skill_uris = descriptor
        .skills
        .iter()
        .filter_map(|reference| match reference {
            ModelSkillReference::Published(uri) => Some(uri.clone()),
            ModelSkillReference::Relative { .. } => None,
        })
        .collect();
    Ok(Compiled {
        info: VehicleModel {
            sha256: hex::encode(Sha256::digest(bytes))
                .try_into()
                .expect("SHA-256"),
            descriptor,
            skill_uris,
            assembly: ground.as_ref().map(|ground| ground.description().clone()),
        },
        module,
        ground,
    })
}

fn check_descriptor(descriptor: &ModelDescriptor, module: &Module) -> Result<()> {
    use ValType::{F32, I32};
    ensure!(
        matches!(
            (descriptor.abi_version, descriptor.assembly.is_some()),
            (1, false) | (2, true)
        ),
        "vehicle descriptor uses an unsupported ABI"
    );
    ensure!(
        plain(&descriptor.name, 80)
            && plain(&descriptor.version, 40)
            && !descriptor.description.trim().is_empty()
            && descriptor.description.len() <= 2048,
        "invalid vehicle model name, version or description"
    );
    sig(module, "vehicle_abi_version", &[], I32)?;
    if descriptor.abi_version == 1 {
        check_rover_exports(descriptor, module)?;
    } else {
        ensure!(
            descriptor.controls.is_empty() && descriptor.observations.is_empty(),
            "assembly channels must use the named assembly bindings"
        );
        sig(module, "vehicle_set_observation", &[I32, F32], I32)?;
        sig(module, "vehicle_step", &[I32, F32], I32)?;
        sig(module, "vehicle_motor_target_rad_s", &[I32], F32)?;
    }
    check_metadata(descriptor, module)
}

fn check_rover_exports(descriptor: &ModelDescriptor, module: &Module) -> Result<()> {
    use ValType::{F32, I32};
    use VehicleControl::*;
    use VehicleObservation::*;
    let controls = [TractionNewtons, YawTorqueNewtonMetres];
    let observations = [
        Tick,
        StepSeconds,
        DistanceMetres,
        ForwardMetresPerSecond,
        CruiseMetresPerSecond,
        HeadingErrorRadians,
        YawRadiansPerSecond,
    ];
    let exact = |actual: &[VehicleControl]| {
        actual.len() == controls.len() && controls.iter().all(|control| actual.contains(control))
    };
    ensure!(
        exact(&descriptor.controls)
            && descriptor.observations.len() == observations.len()
            && observations
                .iter()
                .all(|observation| descriptor.observations.contains(observation)),
        "descriptor's controls or observations do not match vehicle ABI 1"
    );
    sig(module, "vehicle_half_extent_m", &[I32], F32)?;
    sig(module, "vehicle_mass_kg", &[], F32)?;
    sig(
        module,
        "vehicle_traction_n",
        &[I32, F32, F32, F32, F32],
        F32,
    )?;
    sig(module, "vehicle_yaw_torque_nm", &[I32, F32, F32, F32], F32)?;
    Ok(())
}

fn check_metadata(descriptor: &ModelDescriptor, module: &Module) -> Result<()> {
    use ValType::{F32, I32};
    ensure!(
        descriptor.properties.len() <= MAX_PROPERTIES,
        "too many vehicle properties"
    );
    if !descriptor.properties.is_empty() {
        sig(module, "vehicle_property", &[I32], F32)?;
    }
    if descriptor
        .properties
        .iter()
        .any(|property| property.access == PropertyAccess::Tunable)
    {
        sig(module, "vehicle_set_property", &[I32, F32], I32)?;
    }
    let mut slots = BTreeSet::new();
    let mut keys = BTreeSet::new();
    for property in &descriptor.properties {
        ensure!(
            property.slot > 0
                && property.slot <= i32::MAX as u32
                && slots.insert(property.slot)
                && !property.key.is_empty()
                && property.key.len() <= 40
                && property
                    .key
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
                && keys.insert(&property.key)
                && plain(&property.name, 80)
                && plain(&property.unit, 32)
                && property.min.is_finite()
                && property.max.is_finite()
                && (property.min..=property.max).contains(&property.default),
            "invalid vehicle property descriptor"
        );
    }
    ensure!(
        descriptor.documentation.len() <= 8
            && descriptor.documentation.iter().all(|document| {
                plain(&document.title, 80)
                    && !document.markdown.trim().is_empty()
                    && document.markdown.len() <= 8192
            }),
        "invalid model documentation"
    );
    ensure!(
        descriptor.skills.len() <= 8
            && descriptor.skills.iter().all(|reference| match reference {
                ModelSkillReference::Published(uri) =>
                    url::Url::parse(uri.as_str()).is_ok_and(|url| {
                        url.scheme() == "skill"
                            && url.host_str().is_some()
                            && url.username().is_empty()
                            && url.password().is_none()
                            && url.query().is_none()
                            && url.fragment().is_none()
                            && url.path().ends_with("/SKILL.md")
                    }),
                ModelSkillReference::Relative { path } => {
                    crate::source_path::safe_relative(path).is_ok()
                        && path
                            .strip_suffix("/SKILL.md")
                            .and_then(|parent| parent.rsplit('/').next())
                            .is_some_and(veoveo_skills::valid_skill_name)
                }
            }),
        "declared skills must be native skill addresses or relative skill files"
    );
    Ok(())
}

fn plain(text: &str, limit: usize) -> bool {
    !text.trim().is_empty() && text.len() <= limit && !text.chars().any(char::is_control)
}

fn sig(module: &Module, name: &str, params: &[ValType], result: ValType) -> Result<()> {
    let Some(ExternType::Func(signature)) = module.get_export(name) else {
        anyhow::bail!("vehicle is missing the required {name} export");
    };
    ensure!(
        signature.params() == params && signature.results() == [result],
        "vehicle export {name} has the wrong signature"
    );
    Ok(())
}

pub(crate) fn effective(
    descriptor: &ModelDescriptor,
    requested: &[PropertyValue],
) -> Result<Vec<PropertyValue>> {
    ensure!(
        requested.len() <= MAX_PROPERTIES,
        "too many requested vehicle properties"
    );
    let mut overrides = BTreeMap::new();
    for property in requested {
        ensure!(
            overrides.insert(&property.key, property.value).is_none(),
            "duplicate vehicle property"
        );
    }
    let mut result = Vec::with_capacity(descriptor.properties.len());
    for property in &descriptor.properties {
        let value = match overrides.remove(&property.key) {
            Some(value) => {
                ensure!(
                    property.access == PropertyAccess::Tunable,
                    "vehicle property {} is read-only",
                    property.key
                );
                ensure!(
                    (property.min..=property.max).contains(&value),
                    "vehicle property {} is outside its declared bounds",
                    property.key
                );
                value
            }
            None => property.default,
        };
        result.push(PropertyValue {
            key: property.key.clone(),
            value,
        });
    }
    ensure!(
        overrides.is_empty(),
        "vehicle property is not declared by the model"
    );
    Ok(result)
}
