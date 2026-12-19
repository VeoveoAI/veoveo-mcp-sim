//! Revalidate a retained native point and its physical prefix as the caller.
use super::{
    InputDigests, Rover,
    economy::{AppliedMove, MAX_APPLIED_MOVES},
    ledger::ObservationEvent,
    physics::{AuthoredReroute, RouteRefusal},
};
use crate::{
    api::{
        Digest, RunInspection,
        replay::{MAX_ROUTE_ANCESTORS, Replay, RouteAncestor, route_run},
    },
    history::{nexus::project_nexus, producer_revision, snapshot_bytes, snapshot_member},
};
use anyhow::{Context, Result, ensure};
use axionomy_engine::Engine;
use axionomy_store::Point;
use axionomy_studio_api::PointId;
use serde::Deserialize;
use std::collections::BTreeSet;
use veoveo_mcp_artifact::client::ArtifactClient;
use veoveo_types::TaskId;

pub(crate) use crate::relationships::NexusForkOrigin as Binding;

pub(super) struct Evidence {
    pub binding: Binding,
    pub point: Point,
    pub continuation_id: Digest,
    pub recording: Replay,
    pub authored: Vec<AuthoredReroute>,
    pub refused: Vec<RouteRefusal>,
    pub observations: Vec<ObservationEvent>,
    pub moves: Vec<AppliedMove>,
    pub snapshot: Vec<u8>,
}

impl Evidence {
    /// The retained recording is complete, but the selected native prefix
    /// may precede later observations. Reuse the caller's verified snapshot
    /// engine and match the entire point identity before removing a vehicle.
    pub(super) fn remaining_vehicles(
        &self,
        engine: &Engine,
        rovers: &[Rover],
    ) -> Result<Vec<String>> {
        ensure!(
            self.recording
                .vehicles
                .iter()
                .map(|vehicle| vehicle.entity.as_str())
                .eq(rovers.iter().map(|vehicle| vehicle.entity.as_str())),
            "the retained vehicle identities differ from the admitted scenario"
        );
        let mut observed = BTreeSet::new();
        for fact in &self.observations {
            if fact.point.step > self.point.step {
                continue;
            }
            ensure!(
                engine.ancestor(self.point, fact.point.step)? == fact.point
                    && rovers.iter().any(|vehicle| vehicle.entity == fact.entity)
                    && observed.insert(fact.entity.as_str()),
                "an observation disagrees with the selected native prefix"
            );
        }
        Ok(rovers
            .iter()
            .filter(|vehicle| !observed.contains(vehicle.entity.as_str()))
            .map(|vehicle| vehicle.entity.clone())
            .collect())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RecordingFacts {
    input_digests: InputDigests,
    continuation_id: Digest,
    #[serde(default)]
    authored_reroutes: Vec<AuthoredReroute>,
    #[serde(default)]
    refused_reroutes: Vec<RouteRefusal>,
    observations: Vec<ObservationEvent>,
    #[serde(default)]
    native_moves: Vec<AppliedMove>,
}

pub(super) async fn read(
    report: &RunInspection,
    parent_task: TaskId,
    selected: &str,
    artifacts: &ArtifactClient,
) -> Result<Evidence> {
    let point: PointId = selected
        .parse()
        .map_err(|_| anyhow::anyhow!("invalid native fork point"))?;
    ensure!(
        point.to_string() == selected && selected.len() <= 42,
        "invalid native fork point"
    );
    let continuation_id: Digest =
        serde_json::from_value(report.document["executables"]["nexusContinuation"].clone())
            .map_err(|_| {
                anyhow::anyhow!(
                    "the retained run has no compatible physical continuation provenance"
                )
            })?;
    let (snapshot_id, hash) = snapshot_member(&report.document)
        .map_err(|_| anyhow::anyhow!("the parent snapshot binding is unavailable"))?;
    let producer = producer_revision(&report.document)
        .map_err(|_| anyhow::anyhow!("the parent snapshot producer is unavailable"))?;
    let (snapshot, bytes) = tokio::try_join!(
        async {
            snapshot_bytes(snapshot_id, &hash, artifacts)
                .await
                .map_err(|_| anyhow::anyhow!("the retained parent snapshot is unavailable"))
        },
        crate::runs::read_nexus_recording(report, artifacts),
    )?;
    let report = report.clone();
    tokio::task::spawn_blocking(move || -> Result<_> {
        let recording = Replay::read(&bytes)?;
        let facts: RecordingFacts = serde_json::from_slice(&bytes)?;
        let ground = recording
            .ground
            .as_ref()
            .map(super::ground_digest)
            .transpose()?;
        ensure!(
            facts.input_digests
                == serde_json::from_value::<InputDigests>(report.document["inputDigests"].clone())?
                && facts.continuation_id == continuation_id
                && facts.input_digests.ground == ground
                && recording.invocation == parent_task
                && report.document["taskId"] == parent_task.to_string()
                && report.document["physical"]["mission"]["lastTick"] == recording.last_tick(),
            "the retained parent inputs or physical clock disagree"
        );
        let observations: Vec<ObservationEvent> =
            serde_json::from_value(report.document["physical"]["mission"]["observations"].clone())?;
        ensure!(
            serde_json::to_vec(&observations)? == serde_json::to_vec(&facts.observations)?,
            "the retained parent delivery facts disagree"
        );
        verify_native_moves(&report, &recording, &facts.native_moves)?;
        let projected = project_nexus(
            report.report,
            snapshot_id,
            hash,
            producer,
            &report.document,
            Some(point.point()),
            &snapshot,
        )?;
        let tick = boundary_tick(&projected, &recording)?;
        ensure!(
            recording
                .route_ancestors
                .iter()
                .filter(|ancestor| ancestor.through_tick <= tick)
                .count()
                < MAX_ROUTE_ANCESTORS,
            "the physical continuation depth limit was reached"
        );
        Ok(Evidence {
            binding: Binding {
                parent_task,
                point: projected.point,
                tick,
            },
            point: point.point(),
            continuation_id,
            recording,
            authored: facts.authored_reroutes,
            refused: facts.refused_reroutes,
            observations,
            moves: facts.native_moves,
            snapshot,
        })
    })
    .await?
}

pub(super) fn verify_native_moves(
    report: &RunInspection,
    recording: &Replay,
    moves: &[AppliedMove],
) -> Result<()> {
    let reported: Vec<AppliedMove> = report.document["physical"]["mission"]
        .get("nativeMoves")
        .map_or(Ok(Vec::new()), |value| {
            serde_json::from_value(value.clone())
        })?;
    ensure!(
        serde_json::to_vec(&reported)? == serde_json::to_vec(moves)?,
        "the retained parent native moves disagree"
    );
    let mut commands = BTreeSet::new();
    ensure!(
        moves.len() <= MAX_APPLIED_MOVES
            && moves
                .windows(2)
                .all(|pair| pair[0].effective_tick < pair[1].effective_tick)
            && moves.iter().all(|event| {
                let tick = event.effective_tick;
                let run = route_run(&recording.route_ancestors, recording.invocation, tick);
                let command = event.request.command_id;
                (1..=recording.last_tick()).contains(&tick)
                    && commands.insert(command)
                    && event.request.run == run
                    && event.reroute.as_ref()
                        == recording
                            .reroutes
                            .iter()
                            .find(|route| route.command_id == command)
                    && event.reroute.as_ref().is_none_or(|route| {
                        route.effective_tick == tick
                            && route.origin == event.origin
                            && route.source_point == event.request.point.to_string()
                    })
            }),
        "a native move disagrees with its acknowledged physical route"
    );
    Ok(())
}

pub(super) fn prefix_lineage(parent: &Replay, boundary: u32) -> Vec<RouteAncestor> {
    let mut lineage = Vec::new();
    for ancestor in &parent.route_ancestors {
        lineage.push(RouteAncestor {
            run: ancestor.run,
            through_tick: ancestor.through_tick.min(boundary),
        });
        if ancestor.through_tick >= boundary {
            return lineage;
        }
    }
    lineage.push(RouteAncestor {
        run: parent.invocation,
        through_tick: boundary,
    });
    lineage
}

fn boundary_tick(projected: &crate::api::RunTimeline, recording: &Replay) -> Result<u32> {
    let tick = crate::history::nexus::receipt_boundary_tick(
        &projected.point,
        projected
            .ancestors
            .first()
            .context("the native history has no opening point")?,
        projected.nexus_observations.as_deref().unwrap_or_default(),
        projected.nexus_moves.as_deref().unwrap_or_default(),
    )?;
    ensure!(
        tick < recording.last_tick(),
        "the native point is at the end of the physical run"
    );
    Ok(tick)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        admission::digest,
        api::live::NEXUS_FRAME,
        api::replay::RECORDING_FORMAT,
        nexus::{economy, ledger::Ledger, test_world, world},
    };
    use axionomy::{Quantity, path, paths};
    use axionomy_store::Store;
    use serde_json::json;
    use std::collections::BTreeMap;
    use veoveo_mcp_artifact::contract::ArtifactId;

    fn program(offers: economy::MoveList, rate: &str) -> Option<String> {
        let document = serde_json::to_value(offers).unwrap();
        document["moves"]
            .as_array()
            .unwrap()
            .iter()
            .find(|offer| offer["candidate"]["exchange"]["rate"] == rate)
            .and_then(|offer| offer["candidate"]["program"].as_str())
            .map(str::to_owned)
    }

    #[test]
    fn fork_offers_and_commands_reserve_only_the_exact_remaining_observations() {
        // Real admitted warehouse package and native receipts. The positions
        // and ticks below are synthetic component fixtures, not GPU evidence.
        // All four of these accounts exist in the published warehouse opening.
        let rovers =
            ["rover-east", "rover-west", "warehouse-cart", "husky"].map(world::fixture::rover);
        let all = rovers
            .iter()
            .map(|rover| rover.entity.clone())
            .collect::<Vec<_>>();
        let bindings = rovers
            .iter()
            .map(|rover| {
                let account: axionomy::AccountPath =
                    format!("rover/{}", rover.entity).parse().unwrap();
                (
                    rover.entity.clone(),
                    world::ResolvedBinding {
                        entity: veoveo_ontology::EntityId::new(format!(
                            "https://veoveo.ai/vocab/WarehouseWorld/{}",
                            rover.entity
                        ))
                        .unwrap(),
                        instance: None,
                        exchange: paths::Exchange::new(path!("deliver"), Quantity::new(1))
                            .bind(path!("rover"), account),
                    },
                )
            })
            .collect::<BTreeMap<_, _>>();
        let spec: economy::Specification = serde_json::from_value(json!({
            "url":"warehouse.zip", "initialRef":"warehouse/start",
            "candidateSets":["warehouse/dispatch","warehouse/storage"],
            "effects":[{"set":"warehouse/dispatch", "exchange":{"rate":"detour","units":"1","bindings":{"rover":"rover/rover-east"}},
                "reroute":{"entity":"rover-east","destinationXzM":[10.25,-1.5]}}]
        })).unwrap();
        let authored = economy::Authored::admit(
            &spec,
            &test_world::package("nexus-delivery/warehouse-economy"),
            &rovers,
            &bindings,
            world::RoutePolicy {
                mode: world::RouteMode::PermitRequired,
                caller: true,
                script: true,
                native: true,
            },
        )
        .unwrap();
        let native_world = authored.native_world(world::fixture::meaning());
        let directory = tempfile::tempdir().unwrap();
        let root_file = directory.path().join("parent.redb");
        let child_file = directory.path().join("child.redb");
        let parent = TaskId::new();
        let child = TaskId::new();
        let (opening, unrelated, parent_events) = {
            let ledger = Ledger::open(&root_file, parent, &authored, &native_world).unwrap();
            let opening = ledger.head().unwrap();
            // An actual alternate native branch at the same numeric step as
            // the selected west receipt. It is not the selected ancestor.
            let unrelated = ledger
                .engine()
                .unwrap()
                .apply(
                    opening,
                    std::slice::from_ref(authored.exchange("rover-east").unwrap()),
                )
                .unwrap();
            let events = [
                ("rover-west", 3),
                ("rover-east", 6),
                ("warehouse-cart", 8),
                ("husky", 10),
            ]
            .map(|(entity, tick)| {
                ledger
                    .post(
                        entity,
                        tick,
                        &[1.0, 2.0, 3.0],
                        authored.exchange(entity).unwrap(),
                    )
                    .unwrap()
            });
            (opening, unrelated, events)
        };
        let parent_bytes = std::fs::read(&root_file).unwrap();
        let west = parent_events[0].point;
        let east = parent_events[1].point;
        assert_eq!(unrelated.step, west.step);
        assert_ne!(unrelated, west);

        // The same native projector and boundary check used by fork::read
        // validate the synthetic report's real ledger references and receipts.
        let evidence = |selected: Point,
                        task: TaskId,
                        events: &[ObservationEvent],
                        snapshot: &[u8],
                        ancestors: Vec<RouteAncestor>|
         -> Result<Evidence> {
            let last = events.last().unwrap();
            let report = json!({"taskId":task,"inputDigests":{"world":native_world.meaning},"physical":{"mission":{
                "point":last.point,"lastTick":last.tick,"observations":events,"nativeEconomy":authored.description()
            }}});
            let vehicles = rovers
                .iter()
                .map(|rover| {
                    json!({"entity":rover.entity,"halfExtentsM":[0.2,0.2,0.2],
                "startXzM":rover.start_xz_m,"destinationXzM":rover.destination_xz_m})
                })
                .collect::<Vec<_>>();
            let poses = rovers
                .iter()
                .map(|rover| {
                    json!({"entity":rover.entity,"translationM":[0.0,0.5,0.0],
                "rotationXyzw":[0.0,0.0,0.0,1.0],"velocityMps":[0.0,0.0,0.0]})
                })
                .collect::<Vec<_>>();
            let continuation_id = digest(b"synthetic fork boundary fixture");
            let recording = Replay::read(&serde_json::to_vec(
                &json!({"format":RECORDING_FORMAT,"frame":NEXUS_FRAME,
                    "invocation":task,"ticksPerSecond":60,"inputDigests":{"world":native_world.meaning},
                    "continuationId":continuation_id,"vehicles":vehicles,"observations":events,"reroutes":[],"routeAncestors":ancestors,
                    "frames":(0..=last.tick).map(|tick|json!({"tick":tick,"poses":poses})).collect::<Vec<_>>()
                }),
            )?)?;
            let projected = project_nexus(
                ArtifactId::new(),
                ArtifactId::new(),
                digest(snapshot),
                None,
                &report,
                Some(selected),
                snapshot,
            )?;
            let tick = boundary_tick(&projected, &recording)?;
            Ok(Evidence {
                binding: Binding {
                    parent_task: task,
                    point: projected.point,
                    tick,
                },
                point: selected,
                continuation_id,
                recording,
                authored: vec![],
                refused: vec![],
                observations: events.to_vec(),
                moves: vec![],
                snapshot: snapshot.to_vec(),
            })
        };
        let engine = Engine::new(Store::from_bytes(&parent_bytes).unwrap()).unwrap();
        let initial = evidence(opening, parent, &parent_events, &parent_bytes, vec![]).unwrap();
        assert_eq!(initial.remaining_vehicles(&engine, &rovers).unwrap(), all);
        let selected = evidence(west, parent, &parent_events, &parent_bytes, vec![]).unwrap();
        let pending = selected.remaining_vehicles(&engine, &rovers).unwrap();
        assert_eq!(
            pending,
            ["rover-east", "warehouse-cart", "husky"].map(str::to_owned)
        );
        let later = evidence(east, parent, &parent_events, &parent_bytes, vec![]).unwrap();
        let later_pending = later.remaining_vehicles(&engine, &rovers).unwrap();
        assert_eq!(
            later_pending,
            ["warehouse-cart", "husky"].map(str::to_owned)
        );
        let set = path!("warehouse/dispatch");
        let command = |point, program| economy::ApplyMove {
            run: parent,
            point: PointId::from(point),
            set: set.clone(),
            program,
            command_id: uuid::Uuid::new_v4(),
        };
        let offers = |point, pending: &[String]| {
            authored
                .offers_native(&engine, point, Some(set.clone()), pending)
                .unwrap()
        };
        assert!(program(offers(opening, &all), "detour").is_some());
        // The previous all-vehicle preflight loses the actual available
        // detour because west's already consumed cargo is reserved again.
        assert!(program(offers(west, &all), "detour").is_none());
        let detour = command(west, program(offers(west, &pending), "detour").unwrap());
        assert!(authored.check(&engine, &detour, &all).is_err());
        let checked = authored.check(&engine, &detour, &pending).unwrap();
        assert_eq!(checked.exchange.rate(), &path!("detour"));
        let route = checked.reroute.unwrap();
        assert_eq!(route.entity, "rover-east");
        assert_eq!(route.destination_xz_m, [10.25, -1.5]);
        // East is still pending at west despite its later real consumption.
        // Using that pending set at the later, consumed state must continue
        // to enforce conservation, even for an independent economic offer.
        let scan_program = program(offers(east, &later_pending), "scan-label").unwrap();
        let scan = command(east, scan_program);
        assert!(authored.check(&engine, &scan, &pending).is_err());
        assert!(
            authored
                .check(&engine, &scan, &later_pending)
                .unwrap()
                .reroute
                .is_none()
        );
        // An already observed vehicle cannot be offered a route, and the
        // exact formerly available native program cannot bypass that filter.
        assert!(program(offers(east, &later_pending), "detour").is_none());
        assert!(
            authored
                .check(&engine, &command(east, detour.program), &later_pending)
                .is_err()
        );
        let mut forged = evidence(west, parent, &parent_events, &parent_bytes, vec![]).unwrap();
        forged.observations[0].point = unrelated;
        let rejected = forged.remaining_vehicles(&engine, &rovers).unwrap_err();
        assert_eq!(
            rejected.to_string(),
            "an observation disagrees with the selected native prefix"
        );

        // A genuine native fork retains exactly the inherited west receipt.
        // Two own observations committed at one tick establish one complete
        // physical boundary, not two interchangeable same-tick points.
        let child_events = {
            let ledger = Ledger::fork(
                &child_file,
                child,
                &selected,
                &parent_events[..1],
                &[],
                &authored,
                &native_world,
            )
            .unwrap();
            let mut facts = vec![parent_events[0].clone()];
            for (entity, tick) in [("rover-east", 6), ("warehouse-cart", 6), ("husky", 10)] {
                facts.push(
                    ledger
                        .post(
                            entity,
                            tick,
                            &[1.0, 2.0, 3.0],
                            authored.exchange(entity).unwrap(),
                        )
                        .unwrap(),
                );
            }
            facts
        };
        let child_bytes = std::fs::read(child_file).unwrap();
        let child_engine = Engine::new(Store::from_bytes(&child_bytes).unwrap()).unwrap();
        let ancestors = vec![RouteAncestor {
            run: parent,
            through_tick: selected.binding.tick,
        }];
        let inherited =
            evidence(west, child, &child_events, &child_bytes, ancestors.clone()).unwrap();
        assert_eq!(
            inherited
                .remaining_vehicles(&child_engine, &rovers)
                .unwrap(),
            pending
        );
        let rejected = evidence(
            child_events[1].point,
            child,
            &child_events,
            &child_bytes,
            ancestors.clone(),
        )
        .err()
        .unwrap();
        assert_eq!(
            rejected.to_string(),
            "the native point is within several receipts recorded at one physics tick"
        );
        let complete = evidence(
            child_events[2].point,
            child,
            &child_events,
            &child_bytes,
            ancestors,
        )
        .unwrap();
        assert_eq!(complete.binding.tick, 6);
        assert_eq!(
            complete.remaining_vehicles(&child_engine, &rovers).unwrap(),
            ["husky".to_owned()]
        );
        assert_eq!(std::fs::read(root_file).unwrap(), parent_bytes);
    }
}
