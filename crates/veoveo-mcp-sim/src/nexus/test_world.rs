//! A synthetic authorized Lore surface for independently built native examples.
//! It serves real checked source/package bytes under the exact fixture revision.
use axum::{
    Router,
    extract::{OriginalUri, Request},
    http::{HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use std::path::Path;
const REPOSITORY: &str = "abababababababababababababababab";
const REVISION: &str = "cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd";

pub(super) fn source(origin: &str, file: &str) -> String {
    format!("{origin}/lore/repositories/{REPOSITORY}/files/@{REVISION}/{file}")
}
pub(super) fn package(name: &str) -> Vec<u8> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples")
        .join(name);
    let files = crate::source::read(&root).unwrap();
    let package = axionomy_engine::source::build(&files).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("package.redb");
    let store = axionomy_store::Store::open(&path).unwrap();
    package.export(&store).unwrap();
    drop(store);
    axionomy_engine::zipped(&std::fs::read(path).unwrap()).unwrap()
}
pub(super) fn publisher(app: Router, warehouse: Option<Vec<u8>>) -> Router {
    let mut app = app
        .route(
            "/warehouse-world.rhai",
            get(|| async {
                include_bytes!("../../../../examples/nexus-delivery/warehouse-world.rhai")
                    .as_slice()
            }),
        )
        .route(
            "/warehouse-world.jsonld",
            get(|| async {
                include_bytes!("../../../../examples/nexus-delivery/warehouse-world.jsonld")
                    .as_slice()
            }),
        )
        .route(
            "/physical-world.jsonld",
            get(|| async {
                include_bytes!("../../../../examples/nexus-delivery/physical-world.jsonld")
                    .as_slice()
            }),
        );
    if let Some(package) = warehouse {
        app = app.route(
            "/warehouse.zip",
            get(move || {
                let package = package.clone();
                async move { package }
            }),
        );
    }
    Router::new()
        .nest(
            &format!("/lore/repositories/{REPOSITORY}/files/@{REVISION}"),
            app,
        )
        .layer(middleware::from_fn(authorize))
}
async fn authorize(request: Request, next: Next) -> Response {
    if request
        .headers()
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        != Some("Bearer unused")
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let source = request
        .extensions()
        .get::<OriginalUri>()
        .map_or_else(|| request.uri().path(), |uri| uri.0.path())
        .to_owned();
    let mut result = next.run(request).await;
    if result.status().is_success() {
        result
            .headers_mut()
            .insert("lore-revision", HeaderValue::from_static(REVISION));
        result
            .headers_mut()
            .insert("content-location", source.parse().unwrap());
    }
    result
}
