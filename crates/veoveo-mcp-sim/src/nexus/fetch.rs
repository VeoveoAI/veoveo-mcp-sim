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
    pub native_lore: Option<crate::admission::SourceIdentity>,
    content_location: Option<Url>,
    lore_revision: Option<crate::api::Revision>,
    complete_file: bool,
}

impl Source {
    pub fn digest(&self) -> crate::api::Digest {
        hex::encode(Sha256::digest(&self.bytes))
            .try_into()
            .expect("SHA-256")
    }

    pub fn package_file(&self, relative: &str) -> Result<Url> {
        let base = self.content_location.as_ref().unwrap_or(&self.url);
        Ok(base.join(relative)?)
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
        self.read(url, limit, true).await
    }

    pub async fn get_exact(&self, url: Url, limit: usize) -> Result<Source> {
        self.read(url, limit, false).await
    }

    /// Read a logical pinned Lore path without rebasing to a contributing link target.
    pub async fn get_lore(
        &self,
        definition: &crate::api::SourceIdentity,
        path: &str,
        limit: usize,
    ) -> Result<Source> {
        crate::admission::safe_relative(path)?;
        let mut url = self.hub.clone();
        url.set_query(None);
        url.set_fragment(None);
        url.path_segments_mut()
            .map_err(|_| anyhow::anyhow!("invalid Hub URL"))?
            .clear()
            .extend([
                "lore",
                "repositories",
                definition.repository.as_str(),
                "files",
            ])
            .push(&format!("@{}", definition.revision.as_str()))
            .extend(path.split('/'));
        let source = self.get_exact(url, limit).await?;
        ensure!(
            source.complete_file
                && source.lore_revision.as_ref() == Some(&definition.revision)
                && source.native_lore.is_some(),
            "the pinned Lore file identity is unavailable"
        );
        Ok(source)
    }

    async fn read(&self, url: Url, limit: usize, allow_redirect: bool) -> Result<Source> {
        checked(&url)?;
        let on_hub = url.origin() == self.hub.origin();
        let request = if on_hub {
            let token =
                self.caller.hub_bearer().await.map_err(|_| {
                    anyhow::anyhow!("the Hub did not grant authority for this input")
                })?;
            self.trusted.get(url).bearer_auth(token.expose())
        } else if allow_redirect {
            self.public.get(url)
        } else {
            self.trusted.get(url)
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
        let complete_file = response.status() == StatusCode::OK
            && !response
                .headers()
                .contains_key(reqwest::header::CONTENT_RANGE);
        let url = response.url().clone();
        let native_location = if on_hub {
            unique_header(response.headers(), "content-location")
                .and_then(|location| source_location(&self.hub, &url, location))
        } else {
            None
        };
        let lore_revision = on_hub
            .then(|| unique_header(response.headers(), "lore-revision"))
            .flatten()
            .and_then(|revision| revision.to_owned().try_into().ok());
        let (content_location, native_lore) = native_location
            .map(|(url, identity)| (Some(url), Some(identity)))
            .unwrap_or_default();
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
        Ok(Source {
            url,
            bytes,
            native_lore,
            content_location,
            lore_revision,
            complete_file,
        })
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

fn unique_header<'a>(headers: &'a reqwest::header::HeaderMap, name: &str) -> Option<&'a str> {
    let values = headers.get_all(name);
    let mut values = values.iter();
    let first = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(first)
}

fn source_location(
    hub: &Url,
    original: &Url,
    location: &str,
) -> Option<(Url, crate::admission::SourceIdentity)> {
    if original.origin() != hub.origin() || !location.starts_with('/') || location.starts_with("//")
    {
        return None;
    }
    // Reject path normalization before interpreting the contributor identity.
    if location.contains(['\\', '?', '#'])
        || location[1..].split('/').any(|segment| {
            percent_encoding::percent_decode_str(segment)
                .decode_utf8()
                .map_or(true, |decoded| {
                    decoded.is_empty()
                        || decoded == "."
                        || decoded == ".."
                        || decoded.contains(['/', '\\'])
                })
        })
    {
        return None;
    }
    let url = original.join(location).ok()?;
    if checked(&url).is_err() || url.origin() != hub.origin() || url.query().is_some() {
        return None;
    }
    let mut parts = url.path_segments()?;
    (parts.next()? == "lore" && parts.next()? == "repositories").then_some(())?;
    let repository = parts.next()?.to_owned().try_into().ok()?;
    (parts.next()? == "files").then_some(())?;
    let revision = parts
        .next()?
        .strip_prefix('@')?
        .to_owned()
        .try_into()
        .ok()?;
    let segments = parts
        .map(|segment| percent_encoding::percent_decode_str(segment).decode_utf8())
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    if segments.iter().any(|part| part.contains('/')) {
        return None;
    }
    let path = segments.join("/");
    crate::admission::safe_relative(&path).ok()?;
    Some((
        url,
        crate::admission::SourceIdentity {
            repository,
            revision,
            path,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_location_requires_the_hub_and_an_immutable_contributing_file() {
        let hub = Url::parse("https://hub.example/").unwrap();
        let original = hub
            .join("/lore/repositories/root/files/main/link/rover.wasm")
            .unwrap();
        let header = format!(
            "/lore/repositories/{}/files/@{}/nested/test%20%C3%A9/rover.wasm",
            "34".repeat(16),
            "ab".repeat(32)
        );
        let (content_location, source) = source_location(&hub, &original, &header).unwrap();
        assert_eq!(source.repository.as_str(), "34".repeat(16));
        assert_eq!(source.path, "nested/test é/rover.wasm");
        let admitted = Source {
            url: original.clone(),
            bytes: vec![],
            native_lore: Some(source),
            content_location: Some(content_location),
            lore_revision: None,
            complete_file: true,
        };
        assert_eq!(
            admitted.package_file("visual/body.glb").unwrap(),
            hub.join(&header.replace("rover.wasm", "visual/body.glb"))
                .unwrap()
        );
        assert!(
            source_location(
                &hub,
                &original,
                &header.replace(&format!("@{}", "ab".repeat(32)), "main")
            )
            .is_none()
        );
        let other = Url::parse("https://host.example/").unwrap();
        assert!(source_location(&hub, &other, &header).is_none());
        assert!(source_location(&hub, &original, &format!("//host.example{header}")).is_none());
    }
}
