#[tokio::main]
async fn main() -> anyhow::Result<()> {
    veoveo_mcp_sim::server::run().await
}
