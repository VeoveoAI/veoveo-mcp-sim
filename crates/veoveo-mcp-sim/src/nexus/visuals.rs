//! Bounded static GLBs, admitted and reread through the vehicle package.
use crate::api::{Digest, live::MAX_VEHICLE_VISUAL_BYTES};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use url::Url;

const MAX_PACKAGE_VISUAL_BYTES: usize = 12 * 1024 * 1024;
const MAX_HEADER_BYTES: usize = 512 * 1024;
const MAX_DECODED_BYTES: u64 = 32 * 1024 * 1024;
const MAX_ELEMENTS: usize = 256;

/// This locator stays within the admitted Task and never enters viewer data.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct VisualSource {
    url: Url,
    native: Option<crate::api::NativeSourceReceipt>,
}

pub(crate) type Sources = BTreeMap<String, VisualSource>;

#[derive(Default)]
pub(super) struct Admission {
    verified: BTreeMap<Url, (Digest, usize, Option<crate::api::NativeSourceReceipt>)>,
    sources: Sources,
    slots: Vec<super::script::VisualAdmission>,
}

impl Admission {
    pub(super) fn slots(&self) -> &[super::script::VisualAdmission] {
        &self.slots
    }
    pub(super) fn sources(self) -> Sources {
        self.sources
    }

    pub(super) async fn bind(
        &mut self,
        reader: &super::fetch::Reader,
        module: &super::fetch::Source,
        entity: &str,
        assembly: &mut crate::physics_kernel::assembly::GroundAssembly,
    ) -> Result<BTreeMap<String, Digest>> {
        let mut digests = BTreeMap::new();
        let mut paths = BTreeMap::<&str, (Digest, Option<crate::api::NativeSourceReceipt>)>::new();
        let mut remaining = MAX_PACKAGE_VISUAL_BYTES;
        for (link, visual) in &assembly.visuals {
            let (digest, native) = if let Some(existing) = paths.get(visual.file.as_str()) {
                existing.clone()
            } else {
                let url = module.package_file(&visual.file)?;
                let (digest, size, native) = if let Some(existing) = self.verified.get(&url) {
                    existing.clone()
                } else {
                    let source = reader
                        .get_exact(url.clone(), MAX_VEHICLE_VISUAL_BYTES.min(remaining))
                        .await?;
                    validate(&source.bytes)?;
                    let digest = source.digest();
                    let size = source.bytes.len();
                    let native = reader
                        .logical_scenario(&source)?
                        .map(|logical| source.receipt(logical))
                        .transpose()?;
                    self.verified
                        .insert(url, (digest.clone(), size, native.clone()));
                    self.sources
                        .entry(digest.as_str().to_owned())
                        .or_insert(VisualSource {
                            url: source.url,
                            native: native.clone(),
                        });
                    (digest, size, native)
                };
                remaining = remaining
                    .checked_sub(size)
                    .context("vehicle package visuals exceed their size limit")?;
                paths.insert(&visual.file, (digest.clone(), native.clone()));
                (digest, native)
            };
            self.slots.push(super::script::VisualAdmission {
                entity: entity.into(),
                link: link.clone(),
                source: native,
            });
            digests.insert(link.clone(), digest);
        }
        assembly.bind_visuals(&digests)?;
        Ok(digests)
    }
}

impl VisualSource {
    pub(super) async fn read(
        &self,
        reader: &super::fetch::Reader,
        digest: &Digest,
    ) -> Result<Vec<u8>> {
        let source = reader
            .get_exact(self.url.clone(), MAX_VEHICLE_VISUAL_BYTES)
            .await?;
        if let Some(native) = &self.native {
            ensure!(
                source.receipt(native.logical.clone())? == *native,
                "vehicle visual contributor changed"
            );
        }
        ensure!(
            &source.digest() == digest,
            "vehicle visual changed after admission"
        );
        Ok(source.bytes)
    }
}

fn validate(bytes: &[u8]) -> Result<()> {
    ensure!(
        bytes.len() <= MAX_VEHICLE_VISUAL_BYTES && bytes.starts_with(b"glTF\x02\0\0\0"),
        "vehicle visual must be a bounded GLB 2"
    );
    ensure!(word(bytes, 8)? == bytes.len(), "invalid GLB file length");
    let (json, rest) = chunk(bytes.get(12..).context("missing GLB chunks")?, b"JSON")?;
    ensure!(json.len() <= MAX_HEADER_BYTES, "GLB JSON exceeds its limit");
    let (binary, end) = chunk(rest, b"BIN\0")?;
    ensure!(end.is_empty(), "GLB contains unexpected chunks");
    let document: Value = serde_json::from_slice(json)?;
    ensure!(
        document["asset"]["version"] == "2.0"
            && [
                "animations",
                "skins",
                "cameras",
                "extensionsUsed",
                "extensionsRequired"
            ]
            .iter()
            .all(|name| document[*name].is_null()
                || document[*name].as_array().is_some_and(Vec::is_empty)),
        "vehicle visual must have only static self-contained geometry and materials"
    );
    ensure!(
        document["scenes"]
            .as_array()
            .is_some_and(|scenes| scenes.len() == 1)
            && document["meshes"]
                .as_array()
                .is_some_and(|meshes| !meshes.is_empty()),
        "GLB must contain a single mesh scene"
    );
    let buffers = field(&document, "buffers")?;
    ensure!(
        buffers.len() == 1
            && buffers[0].get("uri").is_none()
            && number(&buffers[0], "byteLength")? <= binary.len() as u64,
        "GLB buffers must be embedded"
    );
    let views = field(&document, "bufferViews")?;
    let mut ranges = Vec::with_capacity(views.len());
    for view in views {
        let offset = view.get("byteOffset").and_then(Value::as_u64).unwrap_or(0);
        let size = number(view, "byteLength")?;
        ensure!(
            number(view, "buffer")? == 0
                && offset
                    .checked_add(size)
                    .is_some_and(|end| end <= binary.len() as u64),
            "GLB buffer view exceeds the embedded buffer"
        );
        ranges.push(offset as usize..(offset + size) as usize);
    }
    let mut decoded = 0_u64;
    for accessor in field(&document, "accessors")? {
        ensure!(
            accessor.get("sparse").is_none(),
            "sparse GLB accessors are outside this profile"
        );
        let count = number(accessor, "count")?;
        ensure!(
            count <= 200_000 && number(accessor, "bufferView")? < ranges.len() as u64,
            "GLB geometry exceeds its limits"
        );
        // A supported accessor uses at most 16 32-bit elements per item.
        decoded = decoded
            .checked_add(count * 64)
            .context("GLB geometry exceeds its limits")?;
        ensure!(
            decoded <= MAX_DECODED_BYTES,
            "GLB geometry exceeds its decoded size limit"
        );
    }
    for image in field(&document, "images")? {
        ensure!(
            image.get("uri").is_none() && image["mimeType"] == "image/png",
            "GLB images must be embedded PNGs"
        );
        let range = ranges
            .get(number(image, "bufferView")? as usize)
            .context("missing GLB image buffer")?;
        let png = &binary[range.clone()];
        ensure!(
            png.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"),
            "invalid embedded PNG"
        );
        let dimension = |offset| -> Result<u64> {
            let bytes = png
                .get(offset..offset + 4)
                .context("incomplete embedded PNG header")?;
            let size = u64::from(u32::from_be_bytes(bytes.try_into()?));
            ensure!(
                (1..=4096).contains(&size),
                "embedded image dimension exceeds its limit"
            );
            Ok(size)
        };
        decoded += dimension(16)? * dimension(20)? * 8;
        ensure!(
            decoded <= MAX_DECODED_BYTES,
            "GLB images exceed their decoded size limit"
        );
    }
    // Static node references must form a bounded forest, even before Bevy parses the scene.
    let nodes = field(&document, "nodes")?;
    let mut owned = vec![false; nodes.len()];
    let mut edges = vec![Vec::new(); nodes.len()];
    for (index, node) in nodes.iter().enumerate() {
        for child in field(node, "children")? {
            let child = child
                .as_u64()
                .filter(|value| *value < nodes.len() as u64)
                .context("invalid GLB node")? as usize;
            ensure!(
                !std::mem::replace(&mut owned[child], true),
                "GLB nodes must form a tree"
            );
            edges[index].push(child);
        }
    }
    let mut pending: Vec<_> = owned
        .iter()
        .enumerate()
        .filter_map(|(index, owned)| (!owned).then_some((index, 0)))
        .collect();
    let mut processed = 0;
    while let Some((node, depth)) = pending.pop() {
        ensure!(depth < 24, "GLB scene tree is too deep");
        processed += 1;
        pending.extend(edges[node].iter().map(|child| (*child, depth + 1)));
    }
    ensure!(processed == nodes.len(), "GLB scene has a node cycle");
    for name in ["meshes", "materials", "textures", "samplers"] {
        field(&document, name)?;
    }
    Ok(())
}

fn word(bytes: &[u8], offset: usize) -> Result<usize> {
    Ok(u32::from_le_bytes(
        bytes
            .get(offset..offset + 4)
            .context("invalid GLB header")?
            .try_into()?,
    ) as usize)
}

fn chunk<'a>(bytes: &'a [u8], kind: &[u8; 4]) -> Result<(&'a [u8], &'a [u8])> {
    let length = word(bytes, 0)?;
    ensure!(
        length.is_multiple_of(4) && bytes.get(4..8) == Some(kind.as_slice()),
        "invalid GLB chunk"
    );
    bytes
        .get(8..)
        .and_then(|body| body.split_at_checked(length))
        .context("invalid GLB chunk length")
}

fn field<'a>(value: &'a Value, key: &str) -> Result<&'a [Value]> {
    let Some(value) = value.get(key) else {
        return Ok(&[]);
    };
    let array = value.as_array().context("invalid GLB object array")?;
    ensure!(array.len() <= MAX_ELEMENTS, "GLB has too many objects");
    Ok(array)
}

fn number(value: &Value, key: &str) -> Result<u64> {
    value[key]
        .as_u64()
        .context("invalid GLB geometry or asset index")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{api::vehicle::ModelDescriptor, physics_kernel::assembly};
    use axum::{
        Router,
        extract::Request,
        http::{StatusCode, header},
        middleware::{self, Next},
        response::IntoResponse as _,
        routing::get,
    };
    use serde_json::json;
    use std::{
        net::Ipv4Addr,
        sync::{
            Arc, Mutex,
            atomic::{AtomicUsize, Ordering},
        },
    };
    use veoveo_hub_sdk::client::{HubClient, StaticBearer};

    const BODY: &[u8] = include_bytes!("../../../../examples/nexus-husky/visual/body.glb");
    const WHEEL: &[u8] = include_bytes!("../../../../examples/nexus-husky/visual/wheel.glb");

    fn glb(document: &Value) -> Vec<u8> {
        let mut json = serde_json::to_vec(document).unwrap();
        json.resize(json.len().next_multiple_of(4), b' ');
        let mut bytes = b"glTF\x02\0\0\0".to_vec();
        bytes.extend(((12 + 8 + json.len() + 8 + 4) as u32).to_le_bytes());
        bytes.extend((json.len() as u32).to_le_bytes());
        bytes.extend(b"JSON");
        bytes.extend(json);
        bytes.extend(4_u32.to_le_bytes());
        bytes.extend(b"BIN\0\0\0\0\0");
        bytes
    }

    #[test]
    fn only_bounded_self_contained_static_link_data_is_admitted() {
        let valid = json!({"asset":{"version":"2.0"},"buffers":[{"byteLength":4}],
            "scenes":[{"nodes":[0]}], "nodes":[{"mesh":0}],
            "bufferViews":[{"buffer":0,"byteLength":4}],"accessors":[{"bufferView":0,"count":3}],
            "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}]});
        assert!(validate(&glb(&valid)).is_ok());
        let mut external = valid.clone();
        external["images"] = json!([{"uri":"https://example.invalid/image.png"}]);
        assert!(validate(&glb(&external)).is_err());
        external = valid.clone();
        external["buffers"][0]["uri"] = json!("../other.bin");
        assert!(validate(&glb(&external)).is_err());
        let mut oversized = valid.clone();
        oversized["accessors"][0]["count"] = json!(200_001);
        assert!(validate(&glb(&oversized)).is_err());
        let mut cyclic = valid;
        cyclic["nodes"][0]["children"] = json!([0]);
        assert!(validate(&glb(&cyclic)).is_err());
    }

    #[tokio::test]
    async fn admitted_husky_visuals_reread_the_hub_source_after_access_changes() {
        enum BodySource {
            Available,
            Forbidden,
            Changed,
        }

        veoveo_hub_sdk::tls::install().unwrap();
        let body_source = Arc::new(Mutex::new(BodySource::Available));
        let body_reads = Arc::new(AtomicUsize::new(0));
        let wheel_reads = Arc::new(AtomicUsize::new(0));
        let body_access = body_source.clone();
        let body = body_reads.clone();
        let wheel = wheel_reads.clone();
        let package = format!(
            "/lore/repositories/{}/files/@{}/package",
            "34".repeat(16),
            "ab".repeat(32)
        );
        let canonical_module = format!("{package}/husky.wasm");
        let logical_module = format!(
            "/lore/repositories/{}/files/@{}/linked/husky.wasm",
            "12".repeat(16),
            "cd".repeat(32)
        );
        let body_location = format!("{package}/visual/body.glb");
        let wheel_location = format!("{package}/visual/wheel.glb");
        let alternate_module = format!("{package}/alternate/husky.wasm");
        let alternate_body = format!("{package}/alternate/visual/body.glb");
        let alternate_wheel = format!("{package}/alternate/visual/wheel.glb");
        let alternate_allowed = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let alternate_access = alternate_allowed.clone();
        let app = Router::new()
            .route(
                &alternate_module,
                get({
                    let location = alternate_module.clone();
                    move || {
                        let location = location.clone();
                        async move {
                            (
                                [
                                    (header::CONTENT_LOCATION, location),
                                    (
                                        header::HeaderName::from_static("lore-revision"),
                                        "ab".repeat(32),
                                    ),
                                ],
                                "module",
                            )
                        }
                    }
                }),
            )
            .route(
                &alternate_body,
                get({
                    let location = alternate_body.clone();
                    move || {
                        let location = location.clone();
                        let access = alternate_access.clone();
                        async move {
                            if !access.load(Ordering::Relaxed) {
                                return StatusCode::FORBIDDEN.into_response();
                            }
                            (
                                [
                                    (header::CONTENT_LOCATION, location),
                                    (
                                        header::HeaderName::from_static("lore-revision"),
                                        "ab".repeat(32),
                                    ),
                                ],
                                BODY,
                            )
                                .into_response()
                        }
                    }
                }),
            )
            .route(
                &alternate_wheel,
                get({
                    let location = alternate_wheel.clone();
                    move || {
                        let location = location.clone();
                        async move {
                            (
                                [
                                    (header::CONTENT_LOCATION, location),
                                    (
                                        header::HeaderName::from_static("lore-revision"),
                                        "ab".repeat(32),
                                    ),
                                ],
                                WHEEL,
                            )
                        }
                    }
                }),
            )
            .route(
                &logical_module,
                get(move || {
                    let location = canonical_module.clone();
                    async move {
                        (
                            [
                                (header::CONTENT_LOCATION, location),
                                (
                                    header::HeaderName::from_static("lore-revision"),
                                    "cd".repeat(32),
                                ),
                            ],
                            "module",
                        )
                    }
                }),
            )
            .route(
                &format!("{package}/visual/body.glb"),
                get(move || {
                    let reads = body.clone();
                    let access = body_access.clone();
                    let location = body_location.clone();
                    async move {
                        reads.fetch_add(1, Ordering::Relaxed);
                        match *access.lock().unwrap() {
                            BodySource::Available => (
                                [
                                    (header::CONTENT_LOCATION, location),
                                    (
                                        header::HeaderName::from_static("lore-revision"),
                                        "ab".repeat(32),
                                    ),
                                ],
                                BODY,
                            )
                                .into_response(),
                            BodySource::Forbidden => (
                                StatusCode::FORBIDDEN,
                                [(header::CONTENT_LOCATION, "/private/source/body.glb")],
                                "private publisher refusal detail",
                            )
                                .into_response(),
                            BodySource::Changed => {
                                let mut bytes = BODY.to_vec();
                                *bytes.last_mut().unwrap() ^= 0x01;
                                (
                                    [
                                        (header::CONTENT_LOCATION, location),
                                        (
                                            header::HeaderName::from_static("lore-revision"),
                                            "ab".repeat(32),
                                        ),
                                    ],
                                    bytes,
                                )
                                    .into_response()
                            }
                        }
                    }
                }),
            )
            .route(
                &format!("{package}/visual/wheel.glb"),
                get(move || {
                    wheel.fetch_add(1, Ordering::Relaxed);
                    let location = wheel_location.clone();
                    async move {
                        (
                            [
                                (header::CONTENT_LOCATION, location),
                                (
                                    header::HeaderName::from_static("lore-revision"),
                                    "ab".repeat(32),
                                ),
                            ],
                            WHEEL,
                        )
                    }
                }),
            )
            .layer(middleware::from_fn(
                |request: Request, next: Next| async move {
                    if request
                        .headers()
                        .get(header::AUTHORIZATION)
                        .and_then(|value| value.to_str().ok())
                        != Some("Bearer fixture-caller")
                    {
                        return StatusCode::UNAUTHORIZED.into_response();
                    }
                    next.run(request).await
                },
            ));
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let hub = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let endpoint = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let caller = HubClient::new(
            hub.join("mcp/testing").unwrap(),
            reqwest::Client::new(),
            StaticBearer::new("fixture-caller"),
        );
        let location = hub.join(&logical_module).unwrap();
        let alternate_location = hub.join(&alternate_module).unwrap();
        let reader = crate::nexus::fetch::Reader::new(hub, caller).unwrap();
        let module = reader.get(location, 128).await.unwrap();
        let model: ModelDescriptor =
            serde_json::from_str(include_str!("../../../../examples/nexus-husky/model.json"))
                .unwrap();
        let urdf = include_bytes!("../../../../examples/nexus-husky/husky.urdf");
        let assemble = || assembly::parse(urdf, model.assembly.as_ref().unwrap()).unwrap();
        let (mut east, mut west, mut browser) = (assemble(), assemble(), assemble());
        let mut admission = Admission::default();
        let east_digests = admission
            .bind(&reader, &module, "east", &mut east)
            .await
            .unwrap();
        let west_digests = admission
            .bind(&reader, &module, "west", &mut west)
            .await
            .unwrap();
        assert_eq!(east_digests, west_digests);
        assert_eq!(east_digests.len(), 5);
        assert_eq!(body_reads.load(Ordering::Relaxed), 1);
        assert_eq!(wheel_reads.load(Ordering::Relaxed), 1);
        assert!(
            browser
                .description()
                .parts
                .iter()
                .all(|part| part.visual.is_none())
        );
        browser.bind_visuals(&west_digests).unwrap();
        assert_eq!(browser.description().parts, east.description().parts);
        assert_eq!(browser.description().parts, west.description().parts);
        let slots = admission.slots();
        assert_eq!(slots.len(), 10);
        for (entity, group) in [("east", &slots[..5]), ("west", &slots[5..])] {
            assert!(group.iter().all(|slot| slot.entity == entity));
            assert_eq!(
                group
                    .iter()
                    .map(|slot| slot.link.as_str())
                    .collect::<Vec<_>>(),
                east_digests.keys().map(String::as_str).collect::<Vec<_>>()
            );
            assert!(
                group.iter().all(|slot| slot
                    .source
                    .as_ref()
                    .is_some_and(
                        |receipt| receipt.logical == receipt.contributor && receipt.bytes > 0
                    ))
            );
        }
        for (east, west) in slots[..5].iter().zip(&slots[5..]) {
            assert_eq!(east.source, west.source);
        }
        let alternate = reader.get(alternate_location, 128).await.unwrap();
        let mut alternate_assembly = assemble();
        let alternate_digests = admission
            .bind(&reader, &alternate, "alternate", &mut alternate_assembly)
            .await
            .unwrap();
        assert_eq!(alternate_digests, east_digests);
        let slots = admission.slots();
        assert_eq!(slots.len(), 15);
        for (first, other) in slots[..5].iter().zip(&slots[10..]) {
            let first = first.source.as_ref().unwrap();
            let other = other.source.as_ref().unwrap();
            assert_eq!(first.digest, other.digest);
            assert_ne!(first.contributor, other.contributor);
        }
        let first = slots[0].source.as_ref().unwrap().clone();
        let other = slots[10].source.as_ref().unwrap().clone();
        alternate_allowed.store(false, Ordering::Relaxed);
        assert!(
            reader
                .get_lore(&other.logical, &other.logical.path, other.bytes)
                .await
                .is_err()
        );
        assert_eq!(
            reader
                .get_lore(&first.logical, &first.logical.path, first.bytes)
                .await
                .unwrap()
                .receipt(first.logical.clone())
                .unwrap(),
            first
        );
        alternate_allowed.store(true, Ordering::Relaxed);

        let sources = admission.sources();
        assert_eq!(sources.len(), 2);
        let chassis_digest = &east_digests["base_link"];
        let chassis = &sources[chassis_digest.as_str()];
        assert_eq!(chassis.read(&reader, chassis_digest).await.unwrap(), BODY);
        assert_eq!(body_reads.load(Ordering::Relaxed), 3);

        *body_source.lock().unwrap() = BodySource::Forbidden;
        let denied = chassis.read(&reader, chassis_digest).await.unwrap_err();
        assert_eq!(
            format!("{denied:#}"),
            "simulation input is unavailable or unreadable"
        );
        assert_eq!(body_reads.load(Ordering::Relaxed), 4);
        let tire = &east_digests["front_left_wheel_link"];
        assert_eq!(
            sources[tire.as_str()].read(&reader, tire).await.unwrap(),
            WHEEL
        );
        assert_eq!(wheel_reads.load(Ordering::Relaxed), 2);

        *body_source.lock().unwrap() = BodySource::Available;
        assert_eq!(chassis.read(&reader, chassis_digest).await.unwrap(), BODY);
        assert_eq!(body_reads.load(Ordering::Relaxed), 5);

        *body_source.lock().unwrap() = BodySource::Changed;
        let changed = chassis.read(&reader, chassis_digest).await.unwrap_err();
        assert_eq!(changed.to_string(), "vehicle visual contributor changed");
        assert_eq!(body_reads.load(Ordering::Relaxed), 6);

        *body_source.lock().unwrap() = BodySource::Available;
        let unknown = crate::admission::digest(b"unadmitted visual");
        assert!(!sources.contains_key(unknown.as_str()));
        let mismatch = chassis.read(&reader, &unknown).await.unwrap_err();
        assert_eq!(
            mismatch.to_string(),
            "vehicle visual changed after admission"
        );
        assert_eq!(body_reads.load(Ordering::Relaxed), 7);
        endpoint.abort();
    }
}
