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
    fn opaque_app_uses_bridge_and_native_review_limits_fetch_to_its_own_origin() {
        let html = super::DOCUMENT;
        super::document().unwrap();
        assert!(html.contains("ui/initialize"));
        assert!(html.contains("ui/resource-teardown"));
        assert!(html.contains("tool('list_runs'"));
        assert!(html.contains("tool('inspect_run'"));
        assert!(html.contains("if(fullReview)return fullRequest"));
        assert!(html.contains("fetch('/review/'+encodeURIComponent(fullReview.report.report)"));
        assert!(html.contains("credentials:'same-origin',cache:'no-store',redirect:'error'"));
        assert!(!html.contains("fetch('http"));
        assert!(!html.contains("01a200"));
        assert_eq!(super::uri().server().as_str(), "sim");
    }
}
