//! Reads scenario and model bytes with the same origin boundary as Earth's fetch.
use anyhow::{Context, Result, bail, ensure};
use reqwest::{Client, StatusCode, redirect::Policy};
use sha2::{Digest as _, Sha256};
use std::time::Duration;
use url::Url;
use veoveo_hub_sdk::client::HubClient;

#[derive(Clone)]
pub(super) struct Reader {
    hub: Url,
    caller: HubClient,
    public: Client,
    trusted: Client,
}

pub(super) struct Source {
    pub url: Url,
    pub bytes: Vec<u8>,
}

impl Source {
    pub fn digest(&self) -> crate::api::Digest {
        hex::encode(Sha256::digest(&self.bytes))
            .try_into()
            .expect("SHA-256")
    }
}

impl Reader {
    pub fn new(hub: Url, caller: HubClient) -> Result<Self> {
        let client = || {
            Client::builder()
                .connect_timeout(Duration::from_secs(10))
                .timeout(Duration::from_secs(30))
        };
        let public = client()
            .redirect(Policy::custom(|attempt| {
                if checked(attempt.url()).is_err() || attempt.previous().len() >= 5 {
                    return attempt.stop();
                }
                attempt.follow()
            }))
            .build()?;
        let trusted = client().redirect(Policy::none()).build()?;
        Ok(Self {
            hub,
            caller,
            public,
            trusted,
        })
    }

    pub async fn get(&self, url: Url, limit: usize) -> Result<Source> {
        checked(&url)?;
        let request = if url.origin() == self.hub.origin() {
            let token =
                self.caller.hub_bearer().await.map_err(|_| {
                    anyhow::anyhow!("the Hub did not grant authority for this input")
                })?;
            self.trusted.get(url).bearer_auth(token.expose())
        } else {
            self.public.get(url)
        };
        let mut response = request
            .send()
            .await
            .map_err(|e| e.without_url())
            .context("requesting simulation input")?;
        match response.status() {
            status if status.is_success() => {}
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN | StatusCode::NOT_FOUND => {
                bail!("simulation input is unavailable or unreadable");
            }
            status => bail!("simulation input returned HTTP {status}"),
        }
        let url = response.url().clone();
        ensure!(
            response
                .content_length()
                .is_none_or(|length| length <= limit as u64),
            "simulation input is too large"
        );
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|e| e.without_url())? {
            ensure!(
                chunk.len() <= limit - bytes.len(),
                "simulation input is too large"
            );
            bytes.extend_from_slice(&chunk);
        }
        Ok(Source { url, bytes })
    }
}

pub(super) fn checked(url: &Url) -> Result<()> {
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none()
            && url.as_str().len() <= 8192,
        "expected an HTTP(S) input URL without user information or a fragment"
    );
    Ok(())
}
