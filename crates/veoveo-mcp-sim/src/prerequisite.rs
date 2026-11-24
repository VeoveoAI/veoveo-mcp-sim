//! Current-caller ordinary motion evidence, not a mutable qualification registry.
use crate::{
    MissionStatus,
    admission::{InputFile, Inputs, SelectedInputs, SelectedRobot},
    api::{Digest, MatchController},
    facts::RuntimeFacts,
    game::ParticipantObservation,
    motion::MotionReport,
};
use anyhow::{Context, Result, ensure};
use axionomy_store::Point;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use veoveo_mcp_artifact::{client::ArtifactClient, contract::ArtifactId};

#[derive(Debug, thiserror::Error)]
#[error("selected participant motion evidence is unavailable or incompatible")]
pub(crate) struct EvidenceUnavailable;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MotionEvidence {
    pub report: ArtifactId,
    pub report_sha256: Digest,
    pub point: Point,
    pub semantic_snapshot: ArtifactId,
    pub semantic_snapshot_sha256: Digest,
    pub selected_robot: SelectedRobot,
    pub admitted_world: InputFile,
    pub eligibility_function: String,
    pub final_observation: ParticipantObservation,
}

pub(crate) fn validate(
    report: &Value,
    selected: &SelectedRobot,
    controller: &MatchController,
    facts: &RuntimeFacts,
) -> Result<(SelectedInputs, MotionReport)> {
    ensure!(
        report["physical"]["executionOutcome"] == "finished"
            && report["physical"]["workerExitSuccess"] == true
            && matches!(
                report["physical"]["workerCleanup"].as_str(),
                Some("stdin_closed_exited")
            )
            && report["physical"]["infrastructureError"].is_null()
            && report["infrastructureError"].is_null()
            && report["executionGateClosed"] != true,
        "motion execution was not healthy"
    );
    ensure!(
        report["executables"]["runtimeImage"] == facts.runtime_image
            && report["executables"]["axionomyRevision"] == facts.axionomy_revision.as_str()
            && report["executables"]["worker"]["workerFilesSha256"]
                == serde_json::to_value(&facts.worker.worker_files_sha256)?
            && report["executables"]["worker"]["packages"]
                == serde_json::to_value(&facts.worker.packages)?
            && report["executables"]["worker"]["python"] == facts.worker.python,
        "motion evidence requires this exact worker image and engine"
    );
    ensure!(
        report["controller"]["artifact"] == serde_json::to_value(controller.controller)?
            && report["controller"]["sha256"] == controller.controller_sha256.as_str(),
        "motion controller differs"
    );
    let binding: SelectedInputs = serde_json::from_value(report["selection"].clone())?;
    let actual = binding
        .robot
        .as_ref()
        .context("motion evidence selected no single robot")?;
    ensure!(
        binding.participants.is_empty()
            && selected.manifest_matches_package
            && actual.manifest_matches_package
            && selected.asset == actual.asset
            && selected.package_files == actual.package_files,
        "motion selected model differs or package proof is unavailable"
    );
    let inputs: Inputs = serde_json::from_value(report["inputs"].clone())?;
    let world = binding
        .scene
        .as_ref()
        .context("motion evidence has no admitted world")?;
    ensure!(
        inputs.files.contains(world)
            && inputs.files.contains(&binding.scenario)
            && inputs.files.contains(&binding.mission)
            && inputs.files.contains(&actual.asset)
            && actual
                .package_files
                .iter()
                .all(|file| inputs.files.contains(file))
            && binding.scenario.source == inputs.project
            && report["replay"]["arguments"]["scenario"].as_str()
                == Some(binding.scenario.logical_path.as_str()),
        "motion provenance is not its admitted input closure"
    );
    let motion: MotionReport = serde_json::from_value(report["physical"]["mission"].clone())?;
    let steps = motion.completed_physics_steps.to_string().parse::<u64>()?;
    ensure!(
        motion.status == MissionStatus::Completed
            && serde_json::to_value(motion.invocation_id)? == report["invocationId"]
            && report["invocationId"] == report["taskId"]
            && motion.unreported_physical_tail_known
            && motion.physics_dt_ns == 5_000_000
            && steps > 0
            && steps <= 240_000
            && !motion.observations.is_empty()
            && motion.observations.len() <= 64,
        "motion evidence is not a completed measured ordinary simulation"
    );
    ensure!(
        motion
            .observations
            .iter()
            .map(|o| o.completed_physics_steps)
            .sum::<u64>()
            == steps,
        "motion accepted clock disagrees with observations"
    );
    Ok((binding, motion))
}

pub async fn read(
    artifacts: &ArtifactClient,
    controller: &MatchController,
    selected: &SelectedRobot,
    facts: &RuntimeFacts,
) -> Result<MotionEvidence> {
    async {
        // Existing provenance checks include Sim acting_server and originating Task agreement.
        let inspected = crate::runs::inspect_report(controller.evidence_report, artifacts)
            .await
            .map_err(|_| EvidenceUnavailable)?;
        let (binding, motion) = validate(&inspected.document, selected, controller, facts)?;
        // Independently read the referenced native store, verify its SHA/engine and reach this actual point.
        let native = crate::history::inspect_report(inspected.clone(), None, artifacts)
            .await
            .map_err(|_| EvidenceUnavailable)?;
        let last = motion
            .observations
            .last()
            .context("motion observation missing")?;
        let body = ParticipantObservation {
            start_position_m: last.start_position_m,
            start_orientation_wxyz: last.start_orientation_wxyz,
            position_m: last.position_m,
            orientation_wxyz: last.orientation_wxyz,
            linear_velocity_mps: last.linear_velocity_mps,
            fell: last.fell,
            out_of_bounds: last.out_of_bounds,
        };
        anyhow::Ok(MotionEvidence {
            report: controller.evidence_report,
            report_sha256: inspected.sha256,
            point: motion.point,
            semantic_snapshot: native.snapshot,
            semantic_snapshot_sha256: native.snapshot_sha256,
            selected_robot: binding.robot.context("selected evidence robot missing")?,
            admitted_world: binding.scene.context("selected evidence world missing")?,
            eligibility_function: "eligible".into(),
            final_observation: body,
        })
    }
    .await
    .map_err(|_| EvidenceUnavailable.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::admission::SourceIdentity;
    use crate::facts::WorkerIdentity;
    use serde_json::json;

    // Synthetic retained-report shapes prove admission predicates, not a real
    // controller, native snapshot, motion evaluation or caller grant.
    fn fixture() -> (Value, SelectedRobot, MatchController, RuntimeFacts) {
        let source: SourceIdentity = serde_json::from_value(
            json!({"repository":"ab".repeat(16),"revision":"cd".repeat(32),"path":"/"}),
        )
        .unwrap();
        let file = |path: &str| InputFile {
            logical_path: path.into(),
            source: source.clone(),
            source_path: path.into(),
            address: "synthetic-address".into(),
            sha256: "ef".repeat(32).try_into().unwrap(),
            size: 1,
        };
        let robot = SelectedRobot {
            name: "Synthetic selected model".into(),
            asset: file("library/robots/vendor/model/urdf/model.urdf"),
            package_files: vec![file("library/robots/vendor/model/urdf/model.urdf")],
            source_manifest: None,
            manifest_matches_package: true,
        };
        let selection = SelectedInputs {
            scenario: file("scenarios/ordinary.json"),
            mission_name: None,
            mission: file("missions/ordinary/package.rhai"),
            robot: Some(robot.clone()),
            participants: Default::default(),
            scene: Some(file("evaluation-world.usda")),
        };
        let controller = MatchController {
            controller: ArtifactId::parse("019a5b30-0000-7000-8000-000000000001").unwrap(),
            controller_sha256: "12".repeat(32).try_into().unwrap(),
            evidence_report: ArtifactId::parse("019a5b30-0000-7000-8000-000000000002").unwrap(),
        };
        let facts = RuntimeFacts {
            server_source: source.clone(),
            runtime_image: format!("registry/runtime@sha256:{}", "34".repeat(32)),
            axionomy_revision: crate::facts::AXIONOMY_REVISION
                .to_owned()
                .try_into()
                .unwrap(),
            worker: WorkerIdentity {
                worker_revision_label: "synthetic".into(),
                worker_files_sha256: Default::default(),
                python: "3.12.12".into(),
                packages: Default::default(),
                isaaclab_revision: "ab".repeat(20).try_into().unwrap(),
                robot_lab_revision: "cd".repeat(20).try_into().unwrap(),
                confine_revision: "ef".repeat(20).try_into().unwrap(),
            },
        };
        let inputs = Inputs {
            project: source.clone(),
            library: source,
            controller_size: 1,
            files: vec![
                selection.scenario.clone(),
                selection.mission.clone(),
                selection.scene.clone().unwrap(),
                robot.asset.clone(),
            ],
        };
        let report = json!({"taskId":"019a5b30-0000-7000-8000-000000000001","invocationId":"019a5b30-0000-7000-8000-000000000001","selection":selection,"inputs":inputs,"controller":{"artifact":controller.controller,"sha256":controller.controller_sha256},"executables":facts,
            "replay":{"arguments":{"scenario":"scenarios/ordinary.json"}},"executionGateClosed":false,
            "physical":{"executionOutcome":"finished","workerExitSuccess":true,"workerCleanup":"stdin_closed_exited","infrastructureError":null,
                "mission":{"invocationId":"019a5b30-0000-7000-8000-000000000001","point":{"run":"run-2c82540172d43f970000000000000005","step":6},"status":"completed","physicsDtNs":5000000,"completedPhysicsSteps":"400","unreportedPhysicalTailKnown":true,
                    "observations":[{"sequence":1,"action":"source-owned-gate","outcome":"completed","completedPhysicsSteps":400,"uprightSlowDwellSteps":200,"displacementAlongStartM":0.2,"signedYawRad":0.0,"startPositionM":[0,0,0.32],"startOrientationWxyz":[1,0,0,0],"positionM":[0.2,0,0.32],"orientationWxyz":[1,0,0,0],"linearVelocityMps":[0,0,0],"fell":false,"outOfBounds":false,"semanticRate":"observe/source-owned-gate/pass","nativeStatusAfter":"completed"}]}}});
        (report, robot, controller, facts)
    }

    #[test]
    fn motion_proof_keeps_its_own_world_and_does_not_require_the_ui_server_revision() {
        let (mut report, robot, controller, mut facts) = fixture();
        facts.server_source.revision = "56".repeat(32).try_into().unwrap();
        let (selected, motion) = validate(&report, &robot, &controller, &facts).unwrap();
        assert_eq!(
            selected.scene.unwrap().logical_path,
            "evaluation-world.usda"
        );
        assert_eq!(motion.observations[0].action, "source-owned-gate");
        report["executables"]["runtimeImage"] = json!("different-worker-image");
        assert!(validate(&report, &robot, &controller, &facts).is_err());
    }

    #[test]
    fn proof_rejects_changed_controller_geometry_missing_world_and_partial_motion() {
        let (report, robot, controller, facts) = fixture();
        for pointer in [
            "/controller/sha256",
            "/selection/robot/asset/sha256",
            "/selection/scene/source/revision",
        ] {
            let mut changed = report.clone();
            *changed.pointer_mut(pointer).unwrap() = json!("78".repeat(32));
            assert!(
                validate(&changed, &robot, &controller, &facts).is_err(),
                "{pointer}"
            );
        }
        for pointer in ["/physical/mission/status", "/physical/workerCleanup"] {
            let mut changed = report.clone();
            *changed.pointer_mut(pointer).unwrap() = json!("interrupted");
            assert!(validate(&changed, &robot, &controller, &facts).is_err());
        }
        let mut changed = report.clone();
        changed["physical"]["mission"]["invocationId"] =
            json!("019a5b30-0000-7000-8000-000000000003");
        assert!(validate(&changed, &robot, &controller, &facts).is_err());
        let mut changed = report;
        changed["physical"]["mission"]["completedPhysicsSteps"] = json!("401");
        assert!(validate(&changed, &robot, &controller, &facts).is_err());
    }
}
