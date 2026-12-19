//! Server-side caller-admitted model references and Rhai discovery.
use super::fetch::Source;
use crate::api::vehicle::{
    ModelDocument, ModelSkillReference, NumericProperty, PropertyAccess, VehicleModel,
};
use crate::physics_kernel::model;
pub(super) use crate::physics_kernel::model::{Compiled, effective};
use anyhow::Result;
use rhai::{Array, Dynamic, Engine};

pub(super) fn compile(source: &Source) -> Result<Compiled> {
    let mut model = model::compile(&source.bytes)?;
    if let Some(native) = &source.native_lore {
        model.info.skill_uris = model
            .info
            .descriptor
            .skills
            .iter()
            .filter_map(|reference| match reference {
                ModelSkillReference::Published(uri) => Some(uri.clone()),
                ModelSkillReference::Relative { path } => {
                    crate::package_skills::reference(native, path)
                }
            })
            .collect();
    }
    Ok(model)
}

pub(super) fn register(engine: &mut Engine) {
    engine
        .register_type_with_name::<VehicleModel>("VehicleModel")
        .register_get("abi_version", |model: &mut VehicleModel| {
            i64::from(model.descriptor.abi_version)
        })
        .register_get("sha256", |model: &mut VehicleModel| {
            model.sha256.as_str().to_owned()
        })
        .register_get("name", |model: &mut VehicleModel| {
            model.descriptor.name.clone()
        })
        .register_get("version", |model: &mut VehicleModel| {
            model.descriptor.version.clone()
        })
        .register_get("description", |model: &mut VehicleModel| {
            model.descriptor.description.clone()
        })
        .register_get("controls", |model: &mut VehicleModel| {
            rhai::serde::to_dynamic(&model.descriptor.controls)
        })
        .register_get("observations", |model: &mut VehicleModel| {
            rhai::serde::to_dynamic(&model.descriptor.observations)
        })
        .register_get("assembly", |model: &mut VehicleModel| {
            rhai::serde::to_dynamic(&model.assembly)
        })
        .register_get("assembly_controls", |model: &mut VehicleModel| {
            rhai::serde::to_dynamic(&model.descriptor.assembly)
        })
        .register_get("documentation", |model: &mut VehicleModel| {
            model
                .descriptor
                .documentation
                .iter()
                .cloned()
                .map(Dynamic::from)
                .collect::<Array>()
        })
        .register_get("skills", |model: &mut VehicleModel| {
            model
                .skill_uris
                .iter()
                .map(|uri| Dynamic::from(uri.as_str().to_owned()))
                .collect::<Array>()
        })
        .register_type_with_name::<ModelDocument>("ModelDocument")
        .register_get("title", |document: &mut ModelDocument| {
            document.title.clone()
        })
        .register_get("markdown", |document: &mut ModelDocument| {
            document.markdown.clone()
        })
        .register_get("properties", |model: &mut VehicleModel| {
            model
                .descriptor
                .properties
                .iter()
                .cloned()
                .map(Dynamic::from)
                .collect::<Array>()
        })
        .register_type_with_name::<NumericProperty>("NumericProperty")
        .register_get("key", |property: &mut NumericProperty| property.key.clone())
        .register_get("name", |property: &mut NumericProperty| {
            property.name.clone()
        })
        .register_get("unit", |property: &mut NumericProperty| {
            property.unit.clone()
        })
        .register_get("min", |property: &mut NumericProperty| {
            f64::from(property.min)
        })
        .register_get("max", |property: &mut NumericProperty| {
            f64::from(property.max)
        })
        .register_get("default_value", |property: &mut NumericProperty| {
            f64::from(property.default)
        })
        .register_get("tunable", |property: &mut NumericProperty| {
            property.access == PropertyAccess::Tunable
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rhai_vehicle_discovery_matches_the_mcp_descriptor() {
        let descriptor = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../examples/nexus-delivery/model.json"
        )))
        .unwrap();
        let model = VehicleModel {
            sha256: "a0".repeat(32).try_into().unwrap(),
            descriptor,
            skill_uris: vec![
                veoveo_types::ResourceUri::new("skill://sim/rigging/SKILL.md").unwrap(),
            ],
            assembly: None,
        };
        let engine = super::super::script::test_setup_engine(|_| Err("unexpected fetch".into()), {
            let model = model.clone();
            move |_| Ok(model.clone())
        })
        .unwrap();
        let rhai = engine.eval::<Dynamic>(r#"
            let model = describe_vehicle("ground_rover.wasm");
            let doc = model.documentation[0];
            let property = model.properties[0];
            #{ abiVersion: model.abi_version, name: model.name, version: model.version,
               description: model.description, controls: model.controls, observations: model.observations,
               skills: model.skills, sha256: model.sha256,
               documentation: [#{ title: doc.title, markdown: doc.markdown }],
               property: #{ key: property.key, unit: property.unit, min: property.min,
                             max: property.max, value: property.default_value, tunable: property.tunable } }
        "#).unwrap();
        let actual: serde_json::Value = rhai::serde::from_dynamic(&rhai).unwrap();
        let descriptor = model.descriptor;
        let property = &descriptor.properties[0];
        assert_eq!(
            actual,
            serde_json::json!({
                "abiVersion": descriptor.abi_version, "name": descriptor.name, "version": descriptor.version,
                "description": descriptor.description, "controls": descriptor.controls,
                "observations": descriptor.observations, "documentation": descriptor.documentation,
                "skills": model.skill_uris, "sha256": model.sha256,
                "property": { "key": property.key, "unit": property.unit, "min": f64::from(property.min),
                              "max": f64::from(property.max), "value": f64::from(property.default), "tunable": true }
            })
        );
    }
}
