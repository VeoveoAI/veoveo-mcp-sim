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
struct NexusApp {
    origin: String,
    can_run: bool,
    app_origin: Option<String>,
    browser_execution: bool,
}

fn document(nexus: Option<&NexusApp>) -> std::io::Result<AppHtml> {
    let mut html = source_document();
    if let Some(nexus) = nexus {
        // Url::origin serialization contains only the HTTP(S) scheme/authority.
        html = html.replacen(
            r#"data-nexus-origin="" data-nexus-run="false""#,
            &format!(
                r#"data-nexus-origin="{}" data-nexus-run="{}""#,
                nexus.origin, nexus.can_run
            ),
            1,
        );
        if let Some(origin) = &nexus.app_origin {
            html = html.replacen(
                r#"data-nexus-app-origin="""#,
                &format!(r#"data-nexus-app-origin="{origin}""#),
                1,
            );
            if nexus.can_run && nexus.browser_execution {
                html = html.replacen(
                    r#"data-nexus-browser-run="false""#,
                    r#"data-nexus-browser-run="true""#,
                    1,
                );
            }
        }
    }
    AppHtml::new(html)
}

fn nexus_app(
    domain: &SimMcp,
    context: &rmcp::service::RequestContext<rmcp::RoleServer>,
) -> Option<NexusApp> {
    let identity = veoveo_hub_sdk::hosting::hub_identity(context).ok()?;
    identity
        .grants(&crate::api::SimPermission::RunsRead.name())
        .then(|| NexusApp {
            origin: domain.hub.origin().ascii_serialization(),
            can_run: identity.grants(&crate::api::SimPermission::RunsRun.name()),
            browser_execution: domain.browser_execution,
            app_origin: domain
                .app_origin
                .as_deref()
                .and_then(|origin| url::Url::parse(origin).ok())
                .map(|url| url.origin().ascii_serialization()),
        })
}

pub fn register(routes: RoutesBuilder<SimMcp>) -> RoutesBuilder<SimMcp> {
    routes.app(AppBuilder::new(uri(), "runs")
        .title("Simulation")
        .description("Browse caller-readable project definitions and branches, inspect retained runs and native evidence, and run pinned simulations.")
        .policy(RoutePolicy::permission(crate::api::SimPermission::RunsRead).expect("simulation permission"))
        .reader(|domain: SimMcp, context| async move {
            let nexus = nexus_app(&domain, &context);
            document(nexus.as_ref()).map_err(|_| rmcp::ErrorData::internal_error("Simulation App is unavailable", None))
        }))
}

#[cfg(test)]
mod tests {
    #[test]
    fn browser_launch_requires_permission_a_viewer_kernel_and_an_app_origin() {
        for (can_run, browser_execution, app_origin, expected) in [
            (true, true, Some("https://sim.apps.example"), true),
            (false, true, Some("https://sim.apps.example"), false),
            (true, false, Some("https://sim.apps.example"), false),
            (true, true, None, false),
        ] {
            let html = super::document(Some(&super::NexusApp {
                origin: "https://hub.example".to_owned(),
                can_run,
                app_origin: app_origin.map(str::to_owned),
                browser_execution,
            }))
            .unwrap();
            assert!(
                html.as_str()
                    .contains(&format!(r#"data-nexus-browser-run="{expected}""#))
            );
            if let Some(origin) = app_origin {
                assert!(
                    html.as_str()
                        .contains(&format!(r#"data-nexus-app-origin="{origin}""#))
                );
            }
        }
    }

    #[test]
    fn launcher_has_no_origin_in_the_default_or_full_review_document() {
        assert!(
            super::document(None)
                .unwrap()
                .as_str()
                .contains(r#"data-nexus-origin="""#)
        );
        for can_run in [false, true] {
            let admitted = super::document(Some(&super::NexusApp {
                origin: "https://hub.example".to_owned(),
                can_run,
                app_origin: None,
                browser_execution: false,
            }))
            .unwrap();
            assert!(admitted.as_str().contains(&format!(
                r#"data-nexus-origin="https://hub.example" data-nexus-run="{can_run}""#
            )));
        }
        assert!(super::source_document().contains(r#"data-nexus-origin="""#));
    }

    #[test]
    fn opaque_app_uses_bridge_and_native_review_limits_fetch_to_its_own_origin() {
        let html = super::DOCUMENT;
        super::document(None).unwrap();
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
