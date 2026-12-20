//! Reads scenario and model bytes with the same origin boundary as Earth's fetch.
use crate::{
    api::{NativeSourceReceipt, SourceIdentity},
    history::EvidenceFailure,
};
use anyhow::{Context, Result, bail, ensure};
use reqwest::{Client, StatusCode, redirect::Policy};
use sha2::{Digest as _, Sha256, Sha384};
use std::time::Duration;
use url::Url;
use veoveo_hub_sdk::client::HubClient;
use veoveo_types::Sha384Digest;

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

pub(super) fn sha384(bytes: &[u8]) -> Sha384Digest {
    Sha384Digest::from_bytes(Sha384::digest(bytes).into())
}

impl Source {
    pub fn receipt(&self, logical: SourceIdentity) -> Result<NativeSourceReceipt> {
        ensure!(
            self.complete_file && self.lore_revision.as_ref() == Some(&logical.revision),
            "the pinned source identity is unavailable"
        );
        Ok(NativeSourceReceipt {
            logical,
            contributor: self
                .native_lore
                .clone()
                .context("the contributor is unavailable")?,
            digest: sha384(&self.bytes),
            bytes: self.bytes.len(),
        })
    }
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
        let url = self.lore_url(&SourceIdentity {
            path: path.to_owned(),
            ..definition.clone()
        })?;
        let source = self.get_exact(url, limit).await?;
        if !source.complete_file || source.lore_revision.is_none() || source.native_lore.is_none() {
            return Err(EvidenceFailure::Indeterminate)
                .context("the pinned Lore file identity is unavailable");
        }
        ensure!(
            source.lore_revision.as_ref() == Some(&definition.revision),
            "the pinned Lore file identity is unavailable"
        );
        Ok(source)
    }

    pub fn lore_url(&self, source: &SourceIdentity) -> Result<Url> {
        crate::admission::safe_relative(&source.path)?;
        let mut url = self.hub.clone();
        url.set_query(None);
        url.set_fragment(None);
        url.path_segments_mut()
            .map_err(|_| anyhow::anyhow!("invalid Hub URL"))?
            .clear()
            .extend(["lore", "repositories", source.repository.as_str(), "files"])
            .push(&format!("@{}", source.revision.as_str()))
            .extend(source.path.split('/'));
        Ok(url)
    }

    /// The logical pin of the admitted scenario. The caller's native response,
    /// not a URL supplied by an author, supplies the revision and contributor.
    pub fn logical_scenario(&self, source: &Source) -> Result<Option<SourceIdentity>> {
        if source.url.origin() != self.hub.origin() {
            return Ok(None);
        }
        let Some(mut parts) = source.url.path_segments() else {
            return Ok(None);
        };
        if parts.next() != Some("lore") || parts.next() != Some("repositories") {
            return Ok(None);
        }
        let repository = parts
            .next()
            .context("missing Lore repository")?
            .to_owned()
            .try_into()
            .map_err(|_| anyhow::anyhow!("invalid logical Lore repository"))?;
        ensure!(parts.next() == Some("files"), "invalid logical Lore path");
        let selector = parts.next().context("missing Lore source revision")?;
        let revision = source
            .lore_revision
            .clone()
            .context("the Lore revision is unavailable")?;
        if let Some(exact) = selector.strip_prefix('@') {
            ensure!(
                exact == revision.as_str(),
                "the requested Lore revision differs from the source"
            );
        }
        let path = parts
            .map(|part| percent_encoding::percent_decode_str(part).decode_utf8())
            .collect::<Result<Vec<_>, _>>()?;
        ensure!(
            path.iter().all(|part| !part.contains('/')),
            "encoded path separator"
        );
        let path = path.join("/");
        crate::admission::safe_relative(&path)?;
        let logical = SourceIdentity {
            repository,
            revision,
            path,
        };
        source.receipt(logical.clone())?;
        Ok(Some(logical))
    }

    /// Resolve either a safe relative name in the logical scenario folder or
    /// a canonical explicit pinned native Lore path. Never use a branch, a
    /// public URL or the contributor's folder as an import identity.
    pub fn source_path(
        &self,
        scenario: Option<&SourceIdentity>,
        name: &str,
    ) -> Result<SourceIdentity> {
        ensure!(name.len() <= 512, "source path is too long");
        if name.starts_with('/') {
            let (url, source) = source_location(&self.hub, &self.hub, name)
                .context("expected an exact native Lore file path")?;
            ensure!(
                self.lore_url(&source)? == url && url.path() == name,
                "noncanonical source path"
            );
            return Ok(source);
        }
        crate::admission::safe_relative(name)?;
        let scenario =
            scenario.context("relative semantic sources require a pinned Lore scenario")?;
        let path = scenario
            .path
            .rsplit_once('/')
            .map_or_else(|| name.to_owned(), |(folder, _)| format!("{folder}/{name}"));
        ensure!(path.len() <= 512, "source path is too long");
        Ok(SourceIdentity {
            path,
            ..scenario.clone()
        })
    }

    async fn read(&self, url: Url, limit: usize, allow_redirect: bool) -> Result<Source> {
        checked(&url)?;
        let on_hub = url.origin() == self.hub.origin();
        let request = if on_hub {
            let token = self
                .caller
                .hub_bearer()
                .await
                .map_err(|error| EvidenceFailure::call(&error))
                .context("the Hub did not grant authority for this input")?;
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
            .context(EvidenceFailure::Indeterminate)
            .context("requesting simulation input")?;
        match response.status() {
            status if status.is_success() => {}
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN | StatusCode::NOT_FOUND => {
                bail!("simulation input is unavailable or unreadable");
            }
            status => {
                return Err(EvidenceFailure::Indeterminate)
                    .context(format!("simulation input returned HTTP {status}"));
            }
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
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|e| e.without_url())
            .context(EvidenceFailure::Indeterminate)?
        {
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
