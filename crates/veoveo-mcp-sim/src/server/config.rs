//! The server's configuration. Every flag has its environment variable. The Hub
//! issues the database login and the access-token trust when the server registers, so
//! neither is configured here.
use std::path::PathBuf;

use clap::Parser;
use secrecy::SecretString;
use url::Url;
use veoveo_hub_sdk::{PublicDeployment, parse_allowed_host_authority};

#[derive(Parser)]
#[command(name = "veoveo-mcp-sim", about = "Finite simulation mission server")]
pub(super) struct Args {
    /// Print native public metadata without Hub, database or telemetry startup.
    #[arg(long)]
    pub describe_registration: bool,
    #[arg(long, env = "VEOVEO_DEPLOYMENT_ID")]
    pub deployment_id: veoveo_hub_sdk::DeploymentId,
    #[arg(long, env = "VEOVEO_PORT", default_value_t = 8810)]
    pub port: u16,
    /// The origin where the Hub reaches the server; it serves MCP at
    /// `{public_base_url}/sim/mcp` and registers that URL.
    #[arg(long, env = "VEOVEO_PUBLIC_BASE_URL")]
    pub public_base_url: String,
    /// The Hub's RFC 8414 issuer; registration discovers its endpoint from there.
    #[arg(
        long,
        env = "VEOVEO_HUB_ISSUER",
        required_unless_present = "describe_registration"
    )]
    pub hub_issuer: Option<Url>,
    /// The installation's registration secret, or the placeholder the installation's edge
    /// replaces.
    #[arg(
        long,
        env = "VEOVEO_REGISTRATION_SECRET",
        required_unless_present = "describe_registration",
        hide_env_values = true,
        value_parser = parse_secret
    )]
    pub registration_secret: Option<SecretString>,
    /// Private deployment key and saved native registration retained across process restarts.
    #[arg(
        long,
        env = "VEOVEO_KEY_DIRECTORY",
        default_value = "/var/lib/veoveo/sim/keys"
    )]
    pub key_directory: PathBuf,
    #[arg(long, env = "VEOVEO_ALLOW_LOOPBACK_HOSTS", default_value_t = false)]
    pub allow_loopback_hosts: bool,
    #[arg(
        long = "allowed-host",
        env = "VEOVEO_ALLOWED_HOSTS",
        value_name = "HOST",
        value_delimiter = ',',
        value_parser = parse_allowed_host
    )]
    pub allowed_hosts: Vec<String>,
    /// Serve the Nexus backend without loading legacy worker executables or identity files.
    #[cfg(feature = "nexus")]
    #[arg(long, env = "VEOVEO_SIM_NEXUS_ONLY", default_value_t = false)]
    pub nexus_only: bool,
    /// Maximum simultaneous Nexus worlds in this process.
    #[cfg(feature = "nexus")]
    #[arg(long, env = "VEOVEO_SIM_NEXUS_GPU_JOBS", default_value_t = 2, value_parser = clap::value_parser!(u8).range(1..=4))]
    pub nexus_gpu_jobs: u8,
    #[arg(
        long,
        env = "VEOVEO_SIM_PYTHON",
        default_value = "/usr/local/veoveo/robot_lab/.venv/bin/python"
    )]
    pub worker_python: PathBuf,
    #[arg(
        long,
        env = "VEOVEO_SIM_RUNTIME_ROOT",
        default_value = "/usr/local/veoveo/runtime"
    )]
    pub worker_runtime_root: PathBuf,
    #[arg(
        long,
        env = "VEOVEO_SIM_CONFINE",
        default_value = "/usr/local/bin/veoveo-mcp-thumb"
    )]
    pub confine_program: PathBuf,
    #[arg(
        long,
        env = "VEOVEO_SIM_RUNTIME_IDENTITY",
        default_value = "/usr/local/veoveo/runtime-identity.json"
    )]
    pub runtime_identity: PathBuf,
    #[arg(
        long,
        env = "VEOVEO_SIM_RUNS_DIRECTORY",
        default_value = "/sandbox/state/sim/runs"
    )]
    pub runs_directory: PathBuf,
    #[arg(long, env = "VEOVEO_SIM_WALL_TIMEOUT_SECS", default_value_t = 600)]
    pub wall_timeout_secs: u64,
}

impl Args {
    pub fn public_deployment(&self) -> anyhow::Result<PublicDeployment> {
        PublicDeployment::new(&self.public_base_url)
    }
}

fn parse_secret(value: &str) -> Result<SecretString, String> {
    (!value.is_empty())
        .then(|| SecretString::from(value))
        .ok_or_else(|| "secret must not be empty".to_owned())
}

fn parse_allowed_host(value: &str) -> Result<String, String> {
    let value = value.trim();
    parse_allowed_host_authority(value)
        .map(|_| value.to_owned())
        .ok_or_else(|| "expected a host authority such as vv-tpl-mcp-rust.internal:8810".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hub_and_the_secret_are_required() {
        let base = [
            "veoveo-mcp-sim",
            "--deployment-id",
            "019a5b30-0000-7000-8000-000000000001",
            "--public-base-url",
            "http://vv-tpl-mcp-rust.internal:8810",
        ];
        assert!(Args::try_parse_from(base).is_err());
        let args = Args::try_parse_from(base.into_iter().chain([
            "--hub-issuer",
            "http://vv-hub.internal:8080",
            "--registration-secret",
            "placeholder",
            "--allowed-host",
            "vv-tpl-mcp-rust.internal:8810",
        ]))
        .unwrap();
        assert_eq!(args.port, 8810);
        assert_eq!(args.allowed_hosts, ["vv-tpl-mcp-rust.internal:8810"]);
        assert!(args.public_deployment().is_ok());
    }
    #[test]
    fn offline_description_requires_no_hub_or_admission_credentials() {
        let args = Args::try_parse_from([
            "veoveo-mcp-sim",
            "--describe-registration",
            "--deployment-id",
            "019a5b30-0000-7000-8000-000000000001",
            "--public-base-url",
            "https://sim.example",
        ])
        .unwrap();
        assert!(args.describe_registration);
        assert!(args.hub_issuer.is_none());
        assert!(args.registration_secret.is_none());
        assert!(
            Args::try_parse_from([
                "veoveo-mcp-sim",
                "--describe-registration",
                "--public-base-url",
                "https://sim.example"
            ])
            .is_err()
        );
    }
}
