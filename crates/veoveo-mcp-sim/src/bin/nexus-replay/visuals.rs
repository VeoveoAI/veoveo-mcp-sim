//! Authenticate native AssetServer reads with the viewer's existing CLI grant.
use base64::Engine as _;
use bevy::{
    asset::io::{AssetReader, AssetReaderError, AssetSourceBuilder, PathStream, Reader, VecReader},
    prelude::App,
};
use sha2::{Digest as _, Sha256};
use std::{path::Path, sync::Arc, time::Duration};
use veoveo_hub_sdk::client::HubClient;
use veoveo_hub_sdk_cli::hub::HubAccess;
use veoveo_mcp_sim::{
    api::live::{MAX_VEHICLE_VISUAL_BYTES, ReadVehicleVisual, VehicleVisual},
    link_visuals::LinkVisualSource,
};

struct GrantReader {
    access: HubAccess,
    runtime: Arc<tokio::runtime::Runtime>,
    client: Arc<tokio::sync::OnceCell<HubClient>>,
}

pub(super) fn register(app: &mut App, access: HubAccess) -> std::io::Result<()> {
    let runtime = Arc::new(
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()?,
    );
    let client = Arc::new(tokio::sync::OnceCell::new());
    LinkVisualSource::register(
        app,
        AssetSourceBuilder::new(move || {
            Box::new(GrantReader {
                access: access.clone(),
                runtime: runtime.clone(),
                client: client.clone(),
            })
        }),
    );
    Ok(())
}

impl AssetReader for GrantReader {
    async fn read<'a>(&'a self, path: &'a Path) -> Result<impl Reader + 'a, AssetReaderError> {
        let unavailable = || AssetReaderError::NotFound(path.to_owned());
        let request = path
            .to_str()
            .and_then(ReadVehicleVisual::from_asset_path)
            .ok_or_else(unavailable)?;
        let access = self.access.clone();
        let client = self.client.clone();
        let bytes = self
            .runtime
            .spawn(async move {
                let expected = request.sha256.clone();
                let deadline = Duration::from_secs(30);
                tokio::time::timeout(deadline, async move {
                    let hub = client.get_or_try_init(|| access.client()).await.ok()?;
                    let content = hub.read(request).await.ok()?;
                    verified(content, &expected)
                })
                .await
                .ok()
                .flatten()
            })
            .await
            .map_err(|_| unavailable())?
            .ok_or_else(unavailable)?;
        Ok(VecReader::new(bytes))
    }

    async fn read_meta<'a>(&'a self, path: &'a Path) -> Result<impl Reader + 'a, AssetReaderError> {
        Err::<VecReader, _>(AssetReaderError::NotFound(path.to_owned()))
    }

    async fn read_directory<'a>(
        &'a self,
        path: &'a Path,
    ) -> Result<Box<PathStream>, AssetReaderError> {
        Err(AssetReaderError::NotFound(path.to_owned()))
    }

    async fn is_directory<'a>(&'a self, _: &'a Path) -> Result<bool, AssetReaderError> {
        Ok(false)
    }
}

fn verified(content: VehicleVisual, expected: &veoveo_mcp_sim::api::Digest) -> Option<Vec<u8>> {
    if &content.sha256 != expected
        || content.glb_base64.len() > MAX_VEHICLE_VISUAL_BYTES.div_ceil(3) * 4
    {
        return None;
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(content.glb_base64)
        .ok()?;
    (bytes.len() <= MAX_VEHICLE_VISUAL_BYTES
        && bytes.starts_with(b"glTF\x02\0\0\0")
        && hex::encode(Sha256::digest(&bytes)) == expected.as_str())
    .then_some(bytes)
}
