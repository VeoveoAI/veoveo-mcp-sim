//! The authored interpretation of native physical capabilities. Core owns
//! composition semantics. The native economy owns whether an exchange applies.
use super::{Rover, economy, fetch};
use crate::api::{ObservationMeaning, SourceIdentity, live::NEXUS_FRAME};
use anyhow::{Context, Result, ensure};
use axionomy::paths;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroUsize,
};
use veoveo_hub_sdk::ontology::VocabularyIri;
use veoveo_ontology::{
    CapabilityId, CompositionLimits, EntityId, InstanceId, Participant, ParticipantId, Reference,
    ResolvedPin, RevisionId, ScopeId, ScopePin, SourceBytes, SourceId, SourcePin, SourceRevision,
    TypeId, compose, decode_definition,
};
use veoveo_types::Sha384Digest;

const MAX_SCOPES: usize = 16;
const MAX_SCOPE_BYTES: usize = 256 * 1024;
const PHYSICAL_CAPABILITIES: [&str; 2] = [
    "https://veoveo.ai/vocab/capability/SettledArrival",
    "https://veoveo.ai/vocab/capability/RerouteVehicle",
];
fn bounds() -> CompositionLimits {
    let positive = |limit| NonZeroUsize::new(limit).expect("world bound");
    CompositionLimits {
        sources: positive(MAX_SCOPES),
        bytes: positive(2 * 1024 * 1024),
        depth: positive(8),
        declarations: positive(4096),
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
enum ScopeLocator {
    Relative(RelativeScope),
    Exact(ExactScope),
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RelativeScope {
    scope: ScopeId,
    path: String,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ExactScope {
    scope: ScopeId,
    source: SourceIdentity,
    digest: Sha384Digest,
}
impl ScopeLocator {
    fn resolve(
        &self,
        reader: &fetch::Reader,
        scenario: Option<&SourceIdentity>,
    ) -> Result<(ScopeId, SourceIdentity, Option<Sha384Digest>)> {
        match self {
            Self::Relative(value) => {
                ensure!(
                    !value.path.starts_with('/'),
                    "relative scope source must stay in the pinned scenario tree"
                );
                Ok((
                    value.scope.clone(),
                    reader.source_path(scenario, &value.path)?,
                    None,
                ))
            }
            Self::Exact(value) => {
                ensure!(
                    value.source.path.len() <= 512,
                    "world source path is too long"
                );
                crate::admission::safe_relative(&value.source.path)?;
                Ok((
                    value.scope.clone(),
                    value.source.clone(),
                    Some(value.digest.clone()),
                ))
            }
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Measurement {
    kind: String,
    distance_unit: String,
    speed_unit: String,
    settled_unit: String,
    frame: String,
}
impl Measurement {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.kind == "settledArrival"
                && self.distance_unit == "m"
                && self.speed_unit == "m/s"
                && self.settled_unit == "tick"
                && self.frame == NEXUS_FRAME,
            "the selected observation does not match the physical measurement capability"
        );
        Ok(())
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum RouteMode {
    Direct,
    PermitRequired,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct RoutePolicy {
    pub mode: RouteMode,
    pub caller: bool,
    pub script: bool,
    pub native: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Binding {
    entity: String,
    participant: ParticipantId,
    exchange: paths::Exchange,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ResolvedBinding {
    pub entity: EntityId,
    pub instance: Option<InstanceId>,
    pub exchange: paths::Exchange,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Specification {
    root_scope: ScopeId,
    sources: Vec<ScopeLocator>,
    vehicle_type: TypeId,
    event_type: TypeId,
    event_label: String,
    measurement: Measurement,
    bindings: Vec<Binding>,
    pub route_policy: RoutePolicy,
    pub economy: economy::Specification,
}

/// Authorized provenance of the complete checked interpretation. Only its
/// digest and the public event meaning leave the retained Task.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Admission {
    root: ScopeId,
    sources: BTreeMap<ScopeId, crate::api::NativeSourceReceipt>,
    closure: Vec<ResolvedPin>,
    vehicle_type: TypeId,
    event_type: TypeId,
    event_scope: ScopeId,
    event_definition: Sha384Digest,
    event_label: String,
    measurement: Measurement,
    pub bindings: BTreeMap<String, ResolvedBinding>,
    pub route_policy: RoutePolicy,
    pub economy: crate::api::NativeSourceReceipt,
    pub package_specification: economy::Specification,
}
impl Admission {
    pub(super) fn scope_receipts(
        &self,
    ) -> impl Iterator<Item = (&ScopeId, &crate::api::NativeSourceReceipt)> {
        self.sources.iter()
    }
    pub fn receipts(&self) -> impl Iterator<Item = &crate::api::NativeSourceReceipt> {
        self.sources.values().chain(std::iter::once(&self.economy))
    }
    pub fn definition_source(&self) -> Result<crate::api::NativeSourceReceipt> {
        let receipt = self
            .sources
            .get(&self.event_scope)
            .context("the event's declaring scope is absent")?;
        ensure!(
            receipt.bytes > 0 && receipt.digest == self.event_definition,
            "the event definition receipt differs from its declaring scope"
        );
        Ok(receipt.clone())
    }
    pub fn meaning(&self) -> Result<ObservationMeaning> {
        Ok(ObservationMeaning {
            event_type: VocabularyIri::new(self.event_type.as_str())?,
            label: self.event_label.clone(),
            definition: self.definition_source()?.digest,
            interpretation: fetch::sha384(&serde_json::to_vec(self)?),
        })
    }
}
fn revision(reader: &fetch::Reader, identity: &SourceIdentity) -> Result<SourceRevision> {
    Ok(SourceRevision {
        source: SourceId::new(reader.lore_url(identity)?.to_string())?,
        revision: RevisionId::new(identity.revision.as_str())?,
    })
}

pub(super) async fn admit(
    reader: &fetch::Reader,
    scenario: Option<&SourceIdentity>,
    spec: &Specification,
    rovers: &[Rover],
) -> Result<(Admission, economy::Authored, crate::api::Digest)> {
    ensure!(
        (1..=MAX_SCOPES).contains(&spec.sources.len()),
        "world scope count is outside its bound"
    );
    spec.measurement.validate()?;
    ensure!(
        !spec.event_label.trim().is_empty()
            && spec.event_label.len() <= 96
            && !spec.event_label.chars().any(char::is_control),
        "invalid observation label"
    );
    let mut material = BTreeMap::new();
    let mut unique = BTreeSet::new();
    let mut total = 0usize;
    for locator in &spec.sources {
        let (scope, logical, expected) = locator.resolve(reader, scenario)?;
        ensure!(
            !material.contains_key(&scope) && unique.insert(reader.lore_url(&logical)?.to_string()),
            "duplicate world source"
        );
        let input = reader
            .get_lore(&logical, &logical.path, MAX_SCOPE_BYTES)
            .await?;
        let receipt = input.receipt(logical)?;
        ensure!(
            expected
                .as_ref()
                .is_none_or(|digest| digest == &receipt.digest),
            "world source differs from its expected digest"
        );
        total = total
            .checked_add(input.bytes.len())
            .filter(|total| *total <= bounds().bytes.get())
            .context("world source bytes exceed their bound")?;
        let pin = ScopePin {
            scope: scope.clone(),
            source: SourcePin {
                revision: revision(reader, &receipt.logical)?,
                digest: receipt.digest.clone(),
            },
        };
        let contributor = revision(reader, &receipt.contributor)?;
        material.insert(scope, (pin, contributor, receipt, input.bytes));
    }
    let pins = material
        .iter()
        .map(|(scope, (pin, _, _, _))| (scope.clone(), pin.clone()))
        .collect::<BTreeMap<_, _>>();
    let sources = material
        .values()
        .map(|(pin, contributor, _, bytes)| SourceBytes {
            pin: pin.clone(),
            bytes,
            contributors: BTreeSet::from([contributor.clone()]),
        })
        .collect::<Vec<_>>();
    let available = PHYSICAL_CAPABILITIES
        .into_iter()
        .map(|value| CapabilityId::new(value).expect("native capability"))
        .collect();
    let root = pins
        .get(&spec.root_scope)
        .context("the selected world root is unavailable")?;
    let graph = compose(root, &sources, &available, bounds(), |pin, bytes| {
        decode_definition(pin, bytes, &pins, bounds())
    })?;
    ensure!(
        graph.closure().len() == pins.len(),
        "world sources contain an undeclared scope"
    );
    let vehicle_type =
        graph.resolve_type(graph.root(), &Reference::Id(spec.vehicle_type.clone()))?;
    let event_type = graph.resolve_type(graph.root(), &Reference::Id(spec.event_type.clone()))?;
    ensure!(
        event_type != vehicle_type,
        "the observed event and physical vehicle classes must be distinct"
    );
    let event_scope = graph.types()[&event_type].scope.clone();
    let event_definition = pins[&event_scope].source.digest.clone();
    let mut participants = BTreeSet::new();
    let mut bindings = BTreeMap::new();
    ensure!(
        spec.bindings.len() == rovers.len(),
        "every vehicle needs exactly one world binding"
    );
    for binding in &spec.bindings {
        ensure!(
            rovers.iter().any(|rover| rover.entity == binding.entity)
                && !bindings.contains_key(&binding.entity),
            "world binding does not identify one admitted vehicle"
        );
        let participant = graph.resolve_participant(graph.root(), &binding.participant)?;
        ensure!(
            participants.insert(participant.clone()),
            "world vehicle participants must be distinct"
        );
        let (entity, instance) = match participant {
            Participant::Entity(entity) => (entity, None),
            Participant::Instance(instance) => (
                graph.instances()[&instance].definition.entity.clone(),
                Some(instance),
            ),
        };
        ensure!(
            graph.entities()[&entity]
                .definition
                .types
                .iter()
                .any(|kind| graph.is_subtype(kind, &vehicle_type)),
            "world participant does not have the required vehicle class"
        );
        bindings.insert(
            binding.entity.clone(),
            ResolvedBinding {
                entity,
                instance,
                exchange: binding.exchange.clone(),
            },
        );
    }
    let package = reader.source_path(scenario, &spec.economy.url)?;
    let input = reader
        .get_lore(&package, &package.path, economy::MAX_PACKAGE_BYTES)
        .await?;
    let digest = input.digest();
    let receipt = input.receipt(package)?;
    let specification = spec.economy.clone();
    let physical = rovers.to_vec();
    let selected = bindings.clone();
    let policy = spec.route_policy;
    let economy = tokio::task::spawn_blocking(move || {
        economy::Authored::admit(&specification, &input.bytes, &physical, &selected, policy)
    })
    .await??;
    let admission = Admission {
        root: spec.root_scope.clone(),
        sources: material
            .into_iter()
            .map(|(scope, (_, _, receipt, _))| (scope, receipt))
            .collect(),
        closure: graph.closure().to_vec(),
        vehicle_type,
        event_type,
        event_scope,
        event_definition,
        event_label: spec.event_label.clone(),
        measurement: spec.measurement.clone(),
        bindings,
        route_policy: spec.route_policy,
        economy: receipt,
        package_specification: spec.economy.clone(),
    };
    admission.meaning()?;
    Ok((admission, economy, digest))
}

/// Component-only synthetic world. Uses a native authored opening and the
/// same checked exchange admission as an ordinary scenario. The synthetic
/// source receipts are fixture identities and are never published.
#[cfg(test)]
pub(crate) mod fixture {
    use super::*;
    use serde_json::json;

    pub fn meaning() -> ObservationMeaning {
        ObservationMeaning::fixture()
    }
    pub(in crate::nexus) fn rover(entity: &str) -> Rover {
        Rover {
            vehicle_url: "fixture.wasm".into(),
            entity: entity.into(),
            properties: vec![],
            start_xz_m: [0.0, 0.0],
            destination_xz_m: [1.0, 0.0],
            cruise_mps: 1.0,
            arrival_radius_m: 0.7,
            settle_ticks: 8,
        }
    }
    fn receipt(path: &str, bytes: &[u8]) -> crate::api::NativeSourceReceipt {
        let logical = SourceIdentity {
            repository: "ab".repeat(16).try_into().unwrap(),
            revision: "cd".repeat(32).try_into().unwrap(),
            path: path.into(),
        };
        crate::api::NativeSourceReceipt {
            logical: logical.clone(),
            contributor: logical,
            digest: fetch::sha384(bytes),
            bytes: bytes.len(),
        }
    }
    pub(in crate::nexus) fn build(
        rovers: &[Rover],
    ) -> (Specification, Admission, economy::Authored) {
        build_with_route(rovers, None)
    }

    pub(in crate::nexus) fn build_with_route(
        rovers: &[Rover],
        route: Option<economy::RouteEffect>,
    ) -> (Specification, Admission, economy::Authored) {
        let root = ScopeId::new("https://example.invalid/fixture/world").unwrap();
        let vehicle_type = TypeId::new("https://veoveo.ai/vocab/Vehicle").unwrap();
        let event_type = TypeId::new("https://veoveo.ai/vocab/Delivery").unwrap();
        let bindings = rovers
            .iter()
            .map(|rover| {
                (
                    rover.entity.clone(),
                    ResolvedBinding {
                        entity: EntityId::new(format!("{root}/{}", rover.entity)).unwrap(),
                        instance: None,
                        exchange: economy::fixture::exchange(&rover.entity),
                    },
                )
            })
            .collect::<BTreeMap<_, _>>();
        let route_policy = RoutePolicy {
            mode: if route.is_some() {
                RouteMode::PermitRequired
            } else {
                RouteMode::Direct
            },
            caller: true,
            script: true,
            native: true,
        };
        let measurement = Measurement {
            kind: "settledArrival".into(),
            distance_unit: "m".into(),
            speed_unit: "m/s".into(),
            settled_unit: "tick".into(),
            frame: NEXUS_FRAME.into(),
        };
        let (package, bytes) = economy::fixture::package_with_route(
            &rovers
                .iter()
                .map(|rover| rover.entity.clone())
                .collect::<Vec<_>>(),
            route,
        );
        let economy =
            economy::Authored::admit(&package, &bytes, rovers, &bindings, route_policy).unwrap();
        let declaration =
            serde_json::to_vec(&json!({"fixture":"synthetic","root":root,"bindings":bindings}))
                .unwrap();
        let definition = receipt("fixture.jsonld", &declaration);
        let admission = Admission {
            root: root.clone(),
            sources: BTreeMap::from([(root.clone(), definition.clone())]),
            closure: vec![],
            vehicle_type: vehicle_type.clone(),
            event_type: event_type.clone(),
            event_scope: root.clone(),
            event_definition: definition.digest.clone(),
            event_label: "Delivery".into(),
            measurement: measurement.clone(),
            bindings: bindings.clone(),
            route_policy,
            economy: receipt("fixture.redb", &bytes),
            package_specification: package.clone(),
        };
        let spec = Specification {
            root_scope: root,
            sources: vec![],
            vehicle_type,
            event_type,
            event_label: "Delivery".into(),
            measurement,
            bindings: bindings
                .into_iter()
                .map(|(entity, binding)| Binding {
                    entity,
                    participant: ParticipantId::new(binding.entity.as_str()).unwrap(),
                    exchange: binding.exchange,
                })
                .collect(),
            route_policy,
            economy: package,
        };
        (spec, admission, economy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nexus::{setup, test_world};
    use axum::{Router, routing::get};
    use veoveo_hub_sdk::client::{HubClient, StaticBearer};

    #[tokio::test]
    async fn exact_world_sources_imports_and_independent_native_openings_are_checked() {
        veoveo_hub_sdk::tls::install().unwrap();
        let warehouse = test_world::package("nexus-delivery/warehouse-economy");
        let station = test_world::package("nexus-station-inspection/station-economy");
        let app=Router::new().route("/delivery.rhai",get(||async{r#"
            import "warehouse-world.rhai" as world;
            fn scenario(){#{vehicles:[#{vehicleUrl:"fixture.wasm",entity:"rover-east",startXzM:[0.0,0.0],destinationXzM:[5.0,0.0],cruiseMps:1.0,arrivalRadiusM:0.7,settleTicks:8}],maxTicks:30,world:world::configure(["rover-east"],true)}}
            fn qualifies(d,s,n){n>=8}
        "#}))
        .route("/inspection.rhai",get(||async{include_bytes!("../../../../examples/nexus-station-inspection/inspection.rhai").as_slice()}))
        .route("/station-world.jsonld",get(||async{include_bytes!("../../../../examples/nexus-station-inspection/station-world.jsonld").as_slice()}))
        .route("/station.zip",get(move||{let bytes=station.clone();async move{bytes}}));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let hub = url::Url::parse(&origin).unwrap();
        let caller = HubClient::new(
            hub.join("mcp/testing").unwrap(),
            reqwest::Client::new(),
            StaticBearer::new("unused"),
        );
        let server = tokio::spawn(async move {
            axum::serve(listener, test_world::publisher(app, Some(warehouse)))
                .await
                .unwrap();
        });
        let mut delivery = setup(
            hub.clone(),
            caller.clone(),
            &test_world::source(&origin, "delivery.rhai"),
            None,
        )
        .await
        .unwrap();
        assert_eq!(delivery.script.modules.len(), 1);
        let source = delivery.script.scenario.as_ref().unwrap().logical.clone();
        let (world, economy, _) = admit(
            &delivery.urls.reader,
            Some(&source),
            &delivery.scenario.world,
            &delivery.scenario.vehicles,
        )
        .await
        .unwrap();
        assert_eq!(world.closure.len(), 2);
        assert_eq!(
            world.meaning().unwrap().event_type.as_str(),
            "https://veoveo.ai/vocab/Delivery"
        );
        assert_eq!(
            economy.exchange("rover-east").unwrap().rate().to_string(),
            "deliver"
        );
        let station = setup(
            hub,
            caller,
            &test_world::source(&origin, "inspection.rhai"),
            None,
        )
        .await
        .unwrap();
        let source = station.script.scenario.as_ref().unwrap().logical.clone();
        let (world, economy, _) = admit(
            &station.urls.reader,
            Some(&source),
            &station.scenario.world,
            &station.scenario.vehicles,
        )
        .await
        .unwrap();
        assert_eq!(
            world.meaning().unwrap().event_type.as_str(),
            "https://veoveo.ai/vocab/StationInspection"
        );
        assert_eq!(
            economy
                .exchange("inspection-rover")
                .unwrap()
                .rate()
                .to_string(),
            "inspect"
        );
        let pin = delivery
            .script
            .scenario
            .as_ref()
            .map(|receipt| &receipt.logical);
        let world_spec = &mut delivery.scenario.world;
        world_spec.measurement.speed_unit = "km/h".into();
        assert!(
            admit(
                &delivery.urls.reader,
                pin,
                world_spec,
                &delivery.scenario.vehicles
            )
            .await
            .is_err()
        );
        world_spec.measurement.speed_unit = "m/s".into();
        world_spec.bindings[0].participant =
            ParticipantId::new("https://example.invalid/unimported").unwrap();
        assert!(
            admit(
                &delivery.urls.reader,
                pin,
                world_spec,
                &delivery.scenario.vehicles
            )
            .await
            .is_err()
        );
        server.abort();
    }
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "requires native WebGPU and the independently built ground rover guest"]
    async fn authored_delivery_and_station_use_the_same_native_physical_host() {
        use crate::{
            api::{
                RunCall, RunExecution, RunInspection,
                evidence::{HistoryMember, MemberReceipt, RunEvidence},
                replay::Replay,
            },
            history::nexus::{
                origins::{HistoryProof, resolve_retained_fixture},
                project_nexus,
            },
        };
        use axum::response::IntoResponse;
        use serde_json::json;
        use std::time::Instant;
        use tokio_util::sync::CancellationToken;
        use veoveo_mcp_artifact::contract::ArtifactId;
        use veoveo_types::TaskId;
        veoveo_hub_sdk::tls::install().unwrap();
        let guest = std::fs::read(
            std::env::var_os("VEOVEO_NEXUS_TEST_MODULE")
                .expect("build the independently authored ground rover"),
        )
        .unwrap();
        let warehouse = test_world::package("nexus-delivery/warehouse-economy");
        let station = test_world::package("nexus-station-inspection/station-economy");
        let model = crate::admission::digest(&guest);
        let alternate = guest.clone();
        let allowed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let grant = allowed.clone();
        let app = Router::new()
            .route(
                "/alternate.wasm",
                get(move || {
                    let bytes = alternate.clone();
                    let grant = grant.clone();
                    async move {
                        if grant.load(std::sync::atomic::Ordering::Relaxed) {
                            ([("content-type", "application/wasm")], bytes).into_response()
                        } else {
                            axum::http::StatusCode::FORBIDDEN.into_response()
                        }
                    }
                }),
            )
            .route(
                "/ground_rover.wasm",
                get(move || {
                    let bytes = guest.clone();
                    async move { ([("content-type", "application/wasm")], bytes).into_response() }
                }),
            )
            .route(
                "/delivery.rhai",
                get(|| async {
                    let source = include_str!("../../../../examples/nexus-delivery/delivery.rhai");
                    let (first, second) = source.rsplit_once("vehicleUrl: model_url").unwrap();
                    format!("{first}vehicleUrl: \"alternate.wasm\"{second}")
                }),
            )
            .route(
                "/inspection.rhai",
                get(|| async {
                    include_bytes!("../../../../examples/nexus-station-inspection/inspection.rhai")
                        .as_slice()
                }),
            )
            .route(
                "/station-world.jsonld",
                get(|| async {
                    include_bytes!(
                        "../../../../examples/nexus-station-inspection/station-world.jsonld"
                    )
                    .as_slice()
                }),
            )
            .route(
                "/station.zip",
                get(move || {
                    let bytes = station.clone();
                    async move { bytes }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let hub = url::Url::parse(&origin).unwrap();
        let caller = HubClient::new(
            hub.join("mcp/testing").unwrap(),
            reqwest::Client::new(),
            StaticBearer::new("unused"),
        );
        let server = tokio::spawn(async move {
            axum::serve(listener, test_world::publisher(app, Some(warehouse)))
                .await
                .unwrap();
        });
        let directory = tempfile::tempdir().unwrap();
        for (name, scenario, kind, rate, expected) in [
            ("delivery", "delivery.rhai", "Delivery", "deliver", 2),
            (
                "station",
                "inspection.rhai",
                "StationInspection",
                "inspect",
                1,
            ),
        ] {
            let clock = Instant::now();
            let request = RunCall {
                scenario_url: Some(test_world::source(&origin, scenario)),
                execution: RunExecution::Background,
                parent_report: None,
                fork_point: None,
                fork_move: None,
            };
            let admitted = super::super::admit(hub.clone(), caller.clone(), request, |_| {
                std::future::ready(None)
            })
            .await
            .unwrap();
            admitted
                .reauthorize_interpretation(hub.clone(), caller.clone())
                .await
                .unwrap();
            if name == "delivery" {
                assert_eq!(admitted.input.vehicles[0], admitted.input.vehicles[1]);
                let first = admitted.script.models[0].source.as_ref().unwrap();
                let second = admitted.script.models[1].source.as_ref().unwrap();
                assert_eq!(first.digest, second.digest);
                assert_ne!(first.contributor, second.contributor);
                allowed.store(false, std::sync::atomic::Ordering::Relaxed);
                assert!(
                    admitted
                        .reauthorize_interpretation(hub.clone(), caller.clone())
                        .await
                        .is_err()
                );
                allowed.store(true, std::sync::atomic::Ordering::Relaxed);
                admitted
                    .reauthorize_interpretation(hub.clone(), caller.clone())
                    .await
                    .unwrap();
                let mut invalid = admitted.clone();
                invalid.script.models.pop();
                invalid.input.script = invalid.script.digest().unwrap();
                assert!(invalid.check_interpretation().is_err());
            }
            let loaded = super::super::verify(
                hub.clone(),
                caller.clone(),
                &admitted.request,
                &admitted.input,
            )
            .await
            .unwrap();
            let task = TaskId::new();
            let path = directory.path().join(format!("{name}.redb"));
            let output = path.clone();
            let recording = tokio::task::spawn_blocking(move || {
                super::super::physics::run(loaded, task, &output, &CancellationToken::new(), None)
            })
            .await
            .unwrap()
            .unwrap();
            assert_eq!(recording.observations.len(), expected, "{name}");
            assert!(
                recording.observations.iter().all(|event| event
                    .receipt
                    .exchange()
                    .rate()
                    .to_string()
                    == rate)
            );
            assert_eq!(
                recording.input_digests.world.event_type.as_str(),
                format!("https://veoveo.ai/vocab/{kind}")
            );
            let bytes = serde_json::to_vec(&recording).unwrap();
            let native = std::fs::read(&path).unwrap();
            let replay = Replay::read(&bytes).unwrap();
            assert_eq!(replay.observations.len(), expected);
            let snapshot = ArtifactId::new();
            let report = ArtifactId::new();
            let recording_id = ArtifactId::new();
            let native_hash = crate::admission::digest(&native);
            let recording_hash = crate::admission::digest(&bytes);
            let mut document = json!({
                "format":"https://veoveo.ai/formats/simulation-run",
                "backend":"nexus","taskId":task,"invocationId":task.as_uuid(),
                "execution":"background","inputDigests":recording.input_digests,
                "executables":crate::facts::nexus_executables().unwrap(),
                "nexusStopped":true,"executionGateClosed":false,
                "physical":super::super::task::physical_report(
                    &recording, &native_hash, recording.mission_outcome
                ).unwrap(),
                "infrastructureError":null,"incompleteOutputs":[],
                "outputs":{
                    "semanticSnapshot":{"artifact":snapshot,"sha256":native_hash},
                    "recording":{"artifact":recording_id,"sha256":recording_hash,"size":bytes.len()}
                }
            });
            if let Some(continuation) = &recording.continuation_id {
                document["executables"]["nexusContinuation"] = json!(continuation);
            }
            let report_bytes = serde_json::to_vec_pretty(&document).unwrap();
            let inspection = RunInspection {
                report,
                name: name.into(),
                created_at: String::new(),
                sha256: crate::admission::digest(&report_bytes),
                document: document.clone(),
                replay_arguments: None,
                pose_recording: Some(recording_id),
                recording_geographic: false,
                task_input_reuse: None,
                review_uri: None,
            };
            assert_eq!(
                crate::runs::parse_nexus_recording(&inspection, &bytes)
                    .unwrap()
                    .observations
                    .len(),
                expected
            );
            let mut timeline = project_nexus(
                report,
                snapshot,
                native_hash.clone(),
                Some(serde_json::from_value(json!(crate::facts::AXIONOMY_REVISION)).unwrap()),
                &document,
                None,
                &native,
            )
            .unwrap();
            assert_eq!(timeline.nexus_meaning.as_ref(), Some(replay.meaning()));
            assert_eq!(
                timeline.nexus_observations.as_ref().unwrap().len(),
                expected
            );
            let mut origins =
                resolve_retained_fixture(&[(&inspection, native.as_slice())], None).unwrap();
            origins.definition_source = admitted.definition_source().unwrap();
            timeline.event_origins = Some(origins.clone());
            let member = HistoryMember {
                task,
                report: MemberReceipt {
                    artifact: report,
                    sha256: inspection.sha256.clone(),
                    bytes: report_bytes.len() as u64,
                },
                snapshot: MemberReceipt {
                    artifact: snapshot,
                    sha256: native_hash.clone(),
                    bytes: native.len() as u64,
                },
            };
            let proof = HistoryProof {
                timeline: timeline.clone(),
                report: inspection.clone(),
                admitted: admitted.clone(),
                members: vec![member.clone()],
                recording_failure: None,
            };
            let evidence = super::super::evidence::project_evidence(
                &proof,
                MemberReceipt {
                    artifact: recording_id,
                    sha256: recording_hash.clone(),
                    bytes: bytes.len() as u64,
                },
                &replay,
                None,
            )
            .unwrap();
            assert_eq!(evidence.inputs.models.len(), replay.vehicles.len());
            assert_eq!(
                evidence.server_source_revision,
                crate::facts::server_source_revision().unwrap()
            );
            assert_eq!(
                evidence
                    .limits
                    .contains(&crate::api::evidence::EvidenceLimit::MissingServerSourceRevision),
                evidence.server_source_revision.is_none()
            );
            let wire = serde_json::to_vec(&evidence).unwrap();
            let read: RunEvidence = serde_json::from_slice(&wire).unwrap();
            assert_eq!(serde_json::to_vec(&read).unwrap(), wire);
            let description = super::super::evidence::evidence_description(&read);
            assert_eq!(
                description.direct.values().map(Vec::len).sum::<usize>(),
                4 + expected
            );
            let edges = super::super::evidence::run_edges(&read);
            assert_eq!(edges.len(), 2 * expected + 3);
            for edge in &edges {
                edge.validate().unwrap();
            }
            assert!(
                edges
                    .iter()
                    .filter(|edge| edge.predicate.as_str() == "https://veoveo.ai/vocab/appearsIn")
                    .all(|edge| edge.object.id.as_str() == format!("sim://runs/{task}"))
            );

            assert_eq!(read.report.sha256, crate::admission::digest(&report_bytes));
            assert_eq!(read.report.bytes, report_bytes.len() as u64);
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&report_bytes).unwrap(),
                inspection.document
            );
            println!("run-evidence {name} {}", String::from_utf8(wire).unwrap());
            let mut events = Vec::with_capacity(origins.events.len());
            for origin in &origins.events {
                let point = origin
                    .point
                    .parse::<axionomy_studio_api::PointId>()
                    .unwrap()
                    .point();
                let mut selected = project_nexus(
                    report,
                    snapshot,
                    native_hash.clone(),
                    None,
                    &document,
                    Some(point),
                    &native,
                )
                .unwrap();
                let mut selected_origins =
                    resolve_retained_fixture(&[(&inspection, native.as_slice())], Some(point))
                        .unwrap();
                selected_origins.definition_source = admitted.definition_source().unwrap();
                selected.event_origins = Some(selected_origins);
                // A real observation at this point cannot be cited under a
                // different run's native event identity.
                let wrong = HistoryProof {
                    timeline: selected.clone(),
                    report: inspection.clone(),
                    admitted: admitted.clone(),
                    members: vec![member.clone()],
                    recording_failure: None,
                };
                let error =
                    super::super::evidence::observation(wrong, &origin.point, TaskId::new())
                        .unwrap_err();
                assert_eq!(
                    crate::history::EvidenceFailure::checked(&error),
                    crate::history::EvidenceFailure::Unavailable
                );

                let proof = HistoryProof {
                    timeline: selected,
                    report: inspection.clone(),
                    admitted: admitted.clone(),
                    members: vec![member.clone()],
                    recording_failure: None,
                };
                let event =
                    super::super::evidence::observation(proof, &origin.point, task).unwrap();
                assert_eq!(event.origin, *origin);
                assert_eq!(event.meaning, evidence.history.meaning);
                assert_eq!(
                    super::super::evidence::event_description(&event)
                        .direct
                        .len(),
                    2
                );
                println!(
                    "event-evidence {name} {}",
                    serde_json::to_string(&event).unwrap()
                );
                events.push(event);
            }
            assert_eq!(events.len(), expected);
            let opening = timeline.ancestors[0]
                .parse::<axionomy_studio_api::PointId>()
                .unwrap()
                .point();
            let initial = project_nexus(
                report,
                snapshot,
                native_hash.clone(),
                None,
                &document,
                Some(opening),
                &native,
            )
            .unwrap();
            assert_eq!(initial.nexus_meaning.as_ref(), Some(replay.meaning()));
            assert!(
                initial
                    .nexus_observations
                    .as_ref()
                    .unwrap()
                    .iter()
                    .all(|event| !initial.ancestors.contains(&event.point))
            );
            let engine =
                axionomy_engine::Engine::new(axionomy_store::Store::from_bytes(&native).unwrap())
                    .unwrap();
            let initial_state = engine.reach(opening).unwrap();
            let final_state = engine.reach(recording.native_head).unwrap();
            let balances = if name == "delivery" {
                vec![
                    ("rover/rover-east", "cargo", "delivered"),
                    ("rover/rover-west", "cargo", "delivered"),
                ]
            } else {
                vec![("station/inspector", "pending-inspection", "inspected")]
            };
            for (account, before, after) in balances {
                let account: axionomy::AccountPath = account.parse().unwrap();
                let before: axionomy::AssetPath = before.parse().unwrap();
                let after: axionomy::AssetPath = after.parse().unwrap();
                assert_eq!(
                    initial_state.state.economy.balance(&account, &before),
                    axionomy::Quantity::new(1)
                );
                assert_eq!(
                    initial_state.state.economy.balance(&account, &after),
                    axionomy::Quantity::new(0)
                );
                assert_eq!(
                    final_state.state.economy.balance(&account, &before),
                    axionomy::Quantity::new(0)
                );
                assert_eq!(
                    final_state.state.economy.balance(&account, &after),
                    axionomy::Quantity::new(1)
                );
            }
            println!(
                "world-physical {name} {}",
                json!({"elapsedMs":clock.elapsed().as_millis(),"run":task,"model":model,"reportFixtureId":report,"reportBytes":report_bytes.len(),"reportSha256":read.report.sha256,"snapshotFixtureId":snapshot,"recordingFixtureId":recording_id,"recordingBytes":bytes.len(),"recordingSha256":crate::admission::digest(&bytes),"nativeBytes":native.len(),"nativeSha256":native_hash,"meaning":replay.meaning(),"definitionSource":admitted.definition_source().unwrap(),"tick":replay.last_tick(),"events":recording.observations,"timeline":timeline.nexus_observations})
            );
            if let Some(folder) = std::env::var_os("VEOVEO_WORLD_TEST_OUTPUT") {
                let folder = std::path::PathBuf::from(folder);
                std::fs::create_dir_all(&folder).unwrap();
                std::fs::write(folder.join(format!("{name}-recording.json")), bytes).unwrap();
                std::fs::write(folder.join(format!("{name}-report.json")), &report_bytes).unwrap();
                std::fs::write(
                    folder.join(format!("{name}-timeline.json")),
                    serde_json::to_vec_pretty(&timeline).unwrap(),
                )
                .unwrap();
                std::fs::write(
                    folder.join(format!("{name}-evidence.json")),
                    serde_json::to_vec_pretty(&read).unwrap(),
                )
                .unwrap();
                std::fs::write(
                    folder.join(format!("{name}-events.json")),
                    serde_json::to_vec_pretty(&events).unwrap(),
                )
                .unwrap();
                let retained_report =
                    std::fs::read(folder.join(format!("{name}-report.json"))).unwrap();
                assert_eq!(retained_report, report_bytes);
                assert_eq!(
                    read.report.sha256,
                    crate::admission::digest(&retained_report)
                );
                assert_eq!(read.report.bytes, retained_report.len() as u64);
                std::fs::write(folder.join(format!("{name}.redb")), &native).unwrap();
            }
        }
        server.abort();
    }
}
