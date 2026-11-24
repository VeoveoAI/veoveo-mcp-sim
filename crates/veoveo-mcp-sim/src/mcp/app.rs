//! Sim owns its discoverable self-contained Runs view.
use super::SimMcp;
use veoveo_hub_sdk::{
    apps::{AppHtml, AppUri},
    hosting::{AppBuilder, RoutePolicy, RoutesBuilder},
};

pub const URI: &str = "ui://sim/runs";
const DOCUMENT: &str = include_str!("../../assets/runs.html");

pub fn uri() -> AppUri {
    AppUri::parse(URI).expect("Simulation App URI")
}

pub(crate) fn source_document() -> String {
    DOCUMENT
        .replace(
            "/* SIM_COMPARISON_CODE */",
            include_str!("../../assets/comparison.js"),
        )
        .replace(
            "<!--SIM_HISTORY_STYLE-->",
            &format!(
                "<style>{}</style>",
                include_str!("../../assets/history.css")
            ),
        )
        .replace(
            "<!--SIM_HISTORY_SCRIPT-->",
            &format!(
                "<script>{}</script>",
                include_str!("../../assets/history.js")
            ),
        )
}
fn document() -> std::io::Result<AppHtml> {
    AppHtml::new(source_document())
}

pub fn register(routes: RoutesBuilder<SimMcp>) -> RoutesBuilder<SimMcp> {
    routes.app(AppBuilder::new(uri(), "runs")
        .title("Simulation")
        .description("Browse caller-readable project definitions and branches, inspect retained runs and native evidence, and run pinned simulations.")
        .policy(RoutePolicy::permission(crate::api::SimPermission::RunsRead).expect("simulation permission"))
        .reader(|_: SimMcp, _| async { document().map_err(|_| rmcp::ErrorData::internal_error("Simulation App is unavailable", None)) }))
}

#[cfg(test)]
mod tests {
    #[test]
    fn native_app_has_no_remote_fetch_or_embedded_run_identity() {
        let html = super::DOCUMENT;
        super::document().unwrap();
        assert!(html.contains("ui/initialize"));
        assert!(html.contains("ui/resource-teardown"));
        assert!(html.contains("tool('list_runs'"));
        assert!(html.contains("tool('inspect_run'"));
        assert!(!html.contains("fetch("));
        assert!(!html.contains("01a200"));
        assert_eq!(super::uri().server().as_str(), "sim");
    }
}
