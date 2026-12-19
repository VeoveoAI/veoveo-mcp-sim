//! The deliberately limited OKF/Ossie delivery profile. No SQL interpreter or
//! project code is loaded. The shipped Ossie documents define the supported
//! semantic shape; annotations and spelling of supported SQL whitespace may vary.
use super::{Failure, Resolution};
use crate::api::{
    SourceIdentity,
    metric::{DELIVERY_RUNTIME, Measure, MetricSource, MetricSources, Operation, ResolvedMetric},
};
use anyhow::{Context as _, Result, ensure};
use chrono::{DateTime, NaiveDate, SecondsFormat, Utc};
use serde::{Deserialize, de::DeserializeOwned};
use std::{collections::BTreeSet, future::Future};
use yaml_serde::Value;

const EXPECTED_MODEL: &str =
    include_str!("../../../../../examples/nexus-delivery/knowledge/semantic-model.yaml");
const EXPECTED_MAPPING: &str =
    include_str!("../../../../../examples/nexus-delivery/knowledge/mapping.yaml");
const EXPECTED_ONTOLOGY: &str =
    include_str!("../../../../../examples/nexus-delivery/knowledge/ontology.yaml");
const ATTESTER: &[u8] = include_bytes!(
    "../../../../../examples/nexus-delivery/knowledge/references/attesters/delivery.mjs"
);
const EXECUTOR: &[u8] = include_bytes!(
    "../../../../../examples/nexus-delivery/knowledge/references/execute-delivery.md"
);
const DATASET: &str = "DELIVERY_HISTORY";
const UNIT: &str = "deliveries";
const RECEIPT_FIELDS: &[&str] = &[
    "resolved",
    "operation",
    "report",
    "requestedPoint",
    "point",
    "engineRevision",
    "eventOrigins",
    "value",
];

#[derive(Deserialize)]
struct Index {
    okf_version: String,
}

#[derive(Deserialize)]
struct Metric {
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Deserialize)]
struct Computation {
    #[serde(rename = "type")]
    kind: String,
    runtime: String,
    parameters: Vec<Parameter>,
    computation: String,
    executor: Executor,
    attester: Attester,
    #[serde(rename = "x-veoveo")]
    binding: Binding,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Parameter {
    name: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    required: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Executor {
    resource: String,
    receipt: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Attester {
    resource: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    dataset: String,
    measure: Measure,
    unit: String,
    mapping: String,
}

fn yaml(bytes: &[u8]) -> Result<Value> {
    // Value's YAML mapping deserializer rejects duplicate keys. In contrast to
    // JSON's generic maps, an ambiguous YAML claim never silently overwrites.
    Ok(yaml_serde::from_slice(bytes)?)
}

fn frontmatter<'a, T: DeserializeOwned>(
    bytes: &'a [u8],
    claims: &[&str],
) -> Result<(T, &'a str, Option<DateTime<Utc>>)> {
    let text = std::str::from_utf8(bytes)?;
    let mut lines = text.split_inclusive('\n');
    let opening = lines.next().context("missing OKF frontmatter")?;
    ensure!(
        opening.trim_end_matches(['\r', '\n']) == "---",
        "missing OKF frontmatter"
    );
    let mut end = opening.len();
    let start = end;
    for line in lines {
        if line.trim_end_matches(['\r', '\n']) == "---" {
            let fields = yaml(&bytes[start..end])?;
            let map = fields.as_mapping().context("invalid OKF frontmatter")?;

            for key in map.keys() {
                let key = key.as_str().context("non-string OKF key")?;
                ensure!(
                    !claims
                        .iter()
                        .chain(["stale_after"].iter())
                        .any(|claim| key.eq_ignore_ascii_case(claim) && key != *claim),
                    "case-conflicting OKF execution claim"
                );
            }
            let freshness = parse_freshness(map.get("stale_after"))?;
            return Ok((
                yaml_serde::from_value(fields)?,
                &text[end + line.len()..],
                freshness,
            ));
        }
        end += line.len();
    }
    anyhow::bail!("unclosed OKF frontmatter")
}

fn parse_freshness(value: Option<&Value>) -> Result<Option<DateTime<Utc>>> {
    let Some(value) = value else { return Ok(None) };
    if value.is_null() {
        return Ok(None);
    }
    let text = value.as_str().context("invalid OKF freshness deadline")?;
    if text.is_empty() {
        return Ok(None);
    }
    if text.len() == 10
        && text.as_bytes()[4] == b'-'
        && text.as_bytes()[7] == b'-'
        && text
            .bytes()
            .enumerate()
            .all(|(i, b)| matches!(i, 4 | 7) || b.is_ascii_digit())
    {
        return Ok(Some(
            NaiveDate::parse_from_str(text, "%Y-%m-%d")?
                .and_hms_opt(0, 0, 0)
                .context("invalid midnight")?
                .and_utc(),
        ));
    }
    ensure!(
        matches!(text.as_bytes().get(10), Some(b'T' | b't')),
        "expected RFC3339 date-time"
    );
    Ok(Some(
        DateTime::parse_from_rfc3339(text)?.with_timezone(&Utc),
    ))
}

pub(super) fn require_fresh(deadline: Option<&str>, now: DateTime<Utc>) -> Resolution<()> {
    if let Some(deadline) = deadline {
        let deadline = DateTime::parse_from_rfc3339(deadline)
            .map_err(|_| Failure::Unsupported)?
            .with_timezone(&Utc);
        if now >= deadline {
            return Err(Failure::Stale);
        }
    }
    Ok(())
}

fn metric_path(path: &str) -> Result<(&str, Measure)> {
    crate::admission::safe_relative(path)?;
    ensure!(
        path.len() <= 1024 && !path.contains(['%', '?', '#', ':']),
        "invalid metric path"
    );
    let (directory, file) = path.rsplit_once('/').context("missing metric directory")?;
    let root = if directory == "metrics" {
        ""
    } else {
        directory
            .strip_suffix("/metrics")
            .context("invalid metric directory")?
    };
    let measure = match file {
        "new-deliveries.md" => Measure::NewDeliveries,
        "total-deliveries.md" => Measure::TotalDeliveries,
        _ => anyhow::bail!("unsupported delivery metric"),
    };
    Ok((root, measure))
}

fn in_bundle(root: &str, path: &str) -> String {
    if root.is_empty() {
        path.to_owned()
    } else {
        format!("{root}/{path}")
    }
}

fn resolve_path(root: &str, from: &str, reference: &str) -> Result<String> {
    ensure!(
        !reference.is_empty()
            && reference.len() <= 1024
            && !reference.contains(['?', '#', ':', '\\', '\0', '\r', '\n']),
        "invalid local bundle reference"
    );
    let mut parts = Vec::new();
    let reference = if let Some(relative) = reference.strip_prefix('/') {
        relative
    } else {
        let relative = if root.is_empty() {
            from
        } else {
            from.strip_prefix(root)
                .and_then(|path| path.strip_prefix('/'))
                .context("source outside bundle")?
        };
        parts.extend(
            relative
                .split('/')
                .take(relative.split('/').count() - 1)
                .map(str::to_owned),
        );
        reference
    };
    for segment in reference.split('/') {
        let segment = percent_encoding::percent_decode_str(segment).decode_utf8()?;
        ensure!(
            !segment.is_empty()
                && !segment.contains(['/', '\\', '%', '?', '#', ':', '\0', '\r', '\n']),
            "invalid path segment"
        );
        match segment.as_ref() {
            "." => {}
            ".." => {
                parts.pop().context("reference escapes bundle")?;
            }
            _ => parts.push(segment.into_owned()),
        }
    }
    let path = in_bundle(root, &parts.join("/"));
    crate::admission::safe_relative(&path)?;
    Ok(path)
}

fn computation_link(body: &str) -> Result<&str> {
    // This profile uses one ordinary ATX heading and a standalone inline
    // link. Ignore headings inside fenced code blocks elsewhere in a concept.
    let mut fence: Option<(char, usize)> = None;
    let mut section = false;
    let mut found = false;
    let mut link = None;
    for line in body.lines() {
        let trimmed = line.trim_start_matches(' ');
        let marker = trimmed.chars().next().filter(|&c| matches!(c, '`' | '~'));
        let width = marker.map_or(0, |c| trimmed.chars().take_while(|&m| m == c).count());
        if let Some((open, length)) = fence {
            if marker == Some(open) && width >= length && trimmed[width..].trim().is_empty() {
                fence = None;
            }
            continue;
        }
        if width >= 3 && line.len() - trimmed.len() <= 3 {
            ensure!(!section, "computation section must contain a link");
            fence = marker.map(|c| (c, width));
            continue;
        }
        if line.starts_with('#') {
            let heading = line
                .trim_start_matches('#')
                .trim()
                .trim_end_matches('#')
                .trim();
            section = false;
            if heading.eq_ignore_ascii_case("Computation") {
                ensure!(
                    !found && line.trim_end() == "# Computation",
                    "ambiguous computation section"
                );
                found = true;
                section = true;
            }
            continue;
        }
        if section && !line.trim().is_empty() {
            ensure!(
                link.replace(line.trim()).is_none(),
                "expected one computation link"
            );
        }
    }
    let link = link.context("missing computation link")?;
    let (label, target) = link
        .strip_prefix('[')
        .and_then(|link| link.split_once("]("))
        .context("expected ordinary Markdown link")?;
    ensure!(
        !label.is_empty() && !label.contains(['[', ']']),
        "invalid computation link label"
    );
    let target = target
        .strip_suffix(')')
        .context("unclosed computation link")?;
    ensure!(
        !target.contains(['(', ')', ' ', '\t']),
        "ambiguous computation link"
    );
    Ok(target)
}

fn validate_computation(computation: &Computation, measure: Measure) -> Result<()> {
    ensure!(
        computation.kind == "Attested Computation"
            && computation.runtime == DELIVERY_RUNTIME
            && computation.binding.measure == measure
            && computation.binding.dataset == DATASET
            && computation.binding.unit == UNIT,
        "unsupported computation binding"
    );
    ensure!(
        computation.parameters.len() == 2
            && computation
                .parameters
                .iter()
                .any(|p| p.name == "report" && p.kind == "string" && p.required)
            && computation
                .parameters
                .iter()
                .any(|p| p.name == "point" && p.kind == "string" && !p.required),
        "unsupported parameter binding"
    );
    let fields = computation
        .executor
        .receipt
        .iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    ensure!(
        computation.executor.receipt.len() == RECEIPT_FIELDS.len()
            && fields == RECEIPT_FIELDS.iter().copied().collect(),
        "incomplete receipt contract"
    );
    Ok(())
}

/// Tokenize only the fixed grammar supported by the native owner. Whitespace
/// and SQL keyword case cannot change which measure is selected.
pub(super) fn compile(measure: Measure, expression: &str) -> Result<Operation> {
    ensure!(
        expression.len() <= 256 && expression.is_ascii(),
        "unsupported expression"
    );
    let tokenized = expression
        .replace('(', " ( ")
        .replace(')', " ) ")
        .replace('=', " = ");
    let tokens = tokenized.split_ascii_whitespace().collect::<Vec<_>>();
    let [count, "(", distinct, tail @ .., ")"] = tokens.as_slice() else {
        anyhow::bail!("unsupported expression");
    };
    ensure!(
        count.eq_ignore_ascii_case("count") && distinct.eq_ignore_ascii_case("distinct"),
        "unsupported aggregation"
    );
    let operation = match tail {
        ["event_id"] => Operation::AllDistinctEvents,
        [
            case,
            when,
            "origin_run_id",
            "=",
            "history_run_id",
            then,
            "event_id",
            end,
        ] if [
            (*case, "case"),
            (*when, "when"),
            (*then, "then"),
            (*end, "end"),
        ]
        .into_iter()
        .all(|(actual, expected)| actual.eq_ignore_ascii_case(expected)) =>
        {
            Operation::DistinctOriginEvents
        }
        _ => anyhow::bail!("unsupported expression"),
    };
    ensure!(
        matches!(
            (measure, operation),
            (Measure::NewDeliveries, Operation::DistinctOriginEvents)
                | (Measure::TotalDeliveries, Operation::AllDistinctEvents)
        ),
        "measure and expression disagree"
    );
    Ok(operation)
}

// Only non-executable annotations may differ from the reviewed Ossie profile.
// Keep every other key, its value and the full relationship structure.
fn remove_annotations(value: &mut Value) {
    match value {
        Value::Mapping(map) => {
            for key in ["description", "verbalizes", "display_name"] {
                map.remove(Value::String(key.to_owned()));
            }
            for item in map.values_mut() {
                remove_annotations(item);
            }
        }
        Value::Sequence(items) => items.iter_mut().for_each(remove_annotations),
        _ => {}
    }
}

fn equivalent(mut actual: Value, expected: &str) -> Result<()> {
    let mut expected = yaml(expected.as_bytes())?;
    remove_annotations(&mut actual);
    remove_annotations(&mut expected);
    ensure!(actual == expected, "unsupported Ossie semantic shape");
    Ok(())
}

fn model_expression(bytes: &[u8], selected: Measure) -> Result<String> {
    let mut model = yaml(bytes)?;
    let expected = yaml(EXPECTED_MODEL.as_bytes())?;
    let measures = model
        .get_mut("datasets")
        .and_then(Value::as_sequence_mut)
        .and_then(|datasets| datasets.first_mut())
        .and_then(|dataset| dataset.get_mut("metrics"))
        .and_then(Value::as_sequence_mut)
        .context("missing dataset measures")?;
    let mut selected_expression = None;
    for measure in measures {
        let name = match measure.get("name").and_then(Value::as_str) {
            Some("new_deliveries") => Measure::NewDeliveries,
            Some("total_deliveries") => Measure::TotalDeliveries,
            _ => anyhow::bail!("unsupported measure"),
        };
        let expression = measure
            .get_mut("expression")
            .and_then(|expression| expression.get_mut("sql"))
            .context("missing measure expression")?;
        let sql = expression.as_str().context("expected SQL expression")?;
        compile(name, sql)?;
        if name == selected {
            ensure!(
                selected_expression.replace(sql.to_owned()).is_none(),
                "ambiguous selected measure"
            );
        }
        // Compare semantic shape after checking the actual expression. Normalize
        // to the authored expression for its measure, not a second SQL definition.
        let i = if name == Measure::NewDeliveries { 1 } else { 0 };
        *expression = expected["datasets"][0]["metrics"][i]["expression"]["sql"].clone();
    }
    equivalent(model, EXPECTED_MODEL)?;
    selected_expression.context("missing selected measure")
}

async fn read<F: Future<Output = Resolution<(Vec<u8>, MetricSource)>> + Send>(
    path: &str,
    seen: &mut BTreeSet<String>,
    loader: &mut (impl FnMut(String) -> F + Send),
) -> Resolution<(Vec<u8>, MetricSource)> {
    if !seen.insert(path.to_owned()) {
        return Err(Failure::Unsupported);
    }
    let (bytes, source) = loader(path.to_owned()).await?;
    if bytes.len() > super::FILE_LIMIT || bytes.is_empty() || source.logical_path != path {
        return Err(Failure::DefinitionUnavailable);
    }
    Ok((bytes, source))
}

pub(super) async fn resolve<F: Future<Output = Resolution<(Vec<u8>, MetricSource)>> + Send>(
    definition: SourceIdentity,
    mut loader: impl FnMut(String) -> F + Send,
) -> Resolution<ResolvedMetric> {
    let (root, measure) = metric_path(&definition.path)?;
    let mut seen = BTreeSet::new();
    let (bytes, index) = read(&in_bundle(root, "index.md"), &mut seen, &mut loader).await?;
    let (version, _, index_deadline): (Index, _, _) = frontmatter(&bytes, &["okf_version"])?;
    if version.okf_version != "0.3" {
        return Err(Failure::Unsupported);
    }

    let (bytes, metric) = read(&definition.path, &mut seen, &mut loader).await?;
    let (concept, body, metric_deadline): (Metric, _, _) = frontmatter(&bytes, &["type"])?;
    if concept.kind != "Metric" {
        return Err(Failure::Unsupported);
    }
    let computation_path = resolve_path(root, &definition.path, computation_link(body)?)?;
    if !computation_path.ends_with(".md") {
        return Err(Failure::Unsupported);
    }
    let (bytes, computation_source) = read(&computation_path, &mut seen, &mut loader).await?;
    let (computation, _, computation_deadline): (Computation, _, _) = frontmatter(
        &bytes,
        &[
            "type",
            "runtime",
            "parameters",
            "computation",
            "executor",
            "attester",
            "x-veoveo",
        ],
    )?;
    validate_computation(&computation, measure)?;
    let stale_after = [index_deadline, metric_deadline, computation_deadline]
        .into_iter()
        .flatten()
        .min()
        .map(|date| date.to_rfc3339_opts(SecondsFormat::Nanos, true));
    require_fresh(stale_after.as_deref(), Utc::now())?;
    let model_path = resolve_path(root, &computation_path, &computation.computation)?;
    let mapping_path = resolve_path(root, &computation_path, &computation.binding.mapping)?;
    let (bytes, model) = read(&model_path, &mut seen, &mut loader).await?;
    let expression = model_expression(&bytes, measure)?;
    let (bytes, mapping) = read(&mapping_path, &mut seen, &mut loader).await?;
    let mut mapping_value = yaml(&bytes)?;
    let mapped_model = mapping_value["semantic_model_ref"]["iri"]
        .as_str()
        .context("missing model reference")?;
    if resolve_path(root, &mapping_path, mapped_model)? != model_path {
        return Err(Failure::Unsupported);
    }
    let ontology_ref = mapping_value["ontology_ref"]["iri"]
        .as_str()
        .context("missing ontology reference")?;
    let ontology_path = resolve_path(root, &mapping_path, ontology_ref)?;
    let expected_mapping = yaml(EXPECTED_MAPPING.as_bytes())?;
    mapping_value["semantic_model_ref"]["iri"] =
        expected_mapping["semantic_model_ref"]["iri"].clone();
    mapping_value["ontology_ref"]["iri"] = expected_mapping["ontology_ref"]["iri"].clone();
    equivalent(mapping_value, EXPECTED_MAPPING)?;
    let (bytes, ontology) = read(&ontology_path, &mut seen, &mut loader).await?;
    equivalent(yaml(&bytes)?, EXPECTED_ONTOLOGY)?;
    let executor_path = resolve_path(root, &computation_path, &computation.executor.resource)?;
    let (bytes, executor) = read(&executor_path, &mut seen, &mut loader).await?;
    if bytes != EXECUTOR {
        return Err(Failure::Unsupported);
    }
    let attester_path = resolve_path(root, &computation_path, &computation.attester.resource)?;
    let (bytes, attester) = read(&attester_path, &mut seen, &mut loader).await?;
    if bytes != ATTESTER {
        return Err(Failure::Unsupported);
    }

    require_fresh(stale_after.as_deref(), Utc::now())?;
    Ok(ResolvedMetric {
        definition,
        runtime: DELIVERY_RUNTIME.to_owned(),
        dataset: DATASET.to_owned(),
        measure,
        expression,
        unit: UNIT.to_owned(),
        stale_after,
        sources: MetricSources {
            index,
            metric,
            computation: computation_source,
            model,
            mapping,
            ontology,
            executor,
            attester,
        },
    })
}

#[cfg(test)]
pub(super) fn fixture_file(path: &str) -> Option<&'static [u8]> {
    Some(match path {
        "index.md" => include_bytes!("../../../../../examples/nexus-delivery/knowledge/index.md"),
        "metrics/new-deliveries.md" => include_bytes!(
            "../../../../../examples/nexus-delivery/knowledge/metrics/new-deliveries.md"
        ),
        "metrics/total-deliveries.md" => include_bytes!(
            "../../../../../examples/nexus-delivery/knowledge/metrics/total-deliveries.md"
        ),
        "computations/new-deliveries.md" => include_bytes!(
            "../../../../../examples/nexus-delivery/knowledge/computations/new-deliveries.md"
        ),
        "computations/total-deliveries.md" => include_bytes!(
            "../../../../../examples/nexus-delivery/knowledge/computations/total-deliveries.md"
        ),
        "semantic-model.yaml" => EXPECTED_MODEL.as_bytes(),
        "mapping.yaml" => EXPECTED_MAPPING.as_bytes(),
        "ontology.yaml" => EXPECTED_ONTOLOGY.as_bytes(),
        "references/execute-delivery.md" => EXECUTOR,
        "references/attesters/delivery.mjs" => ATTESTER,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(path: &str) -> SourceIdentity {
        SourceIdentity {
            repository: "ab".repeat(16).try_into().unwrap(),
            revision: "cd".repeat(32).try_into().unwrap(),
            path: path.to_owned(),
        }
    }

    async fn load(
        measure: &str,
        replacement: Option<(&str, String)>,
    ) -> Resolution<ResolvedMetric> {
        let definition = fixture(&format!("nested/bundle/metrics/{measure}.md"));
        resolve(definition, |path: String| {
            let replacement = replacement.clone();
            async move {
                let file = path.strip_prefix("nested/bundle/").unwrap();
                let bytes = if let Some((name, replacement)) = &replacement {
                    if *name == file {
                        replacement.as_bytes().to_vec()
                    } else {
                        fixture_file(file)
                            .ok_or(Failure::DefinitionUnavailable)?
                            .to_vec()
                    }
                } else {
                    fixture_file(file)
                        .ok_or(Failure::DefinitionUnavailable)?
                        .to_vec()
                };
                let source = MetricSource {
                    logical_path: path.to_owned(),
                    contributor: fixture(file),
                    sha256: crate::admission::digest(&bytes),
                    size: bytes.len() as u64,
                };
                Ok((bytes, source))
            }
        })
        .await
    }

    #[tokio::test]
    async fn authored_profiles_resolve_with_current_exact_file_receipts() {
        for (name, measure, expected) in [
            (
                "new-deliveries",
                Measure::NewDeliveries,
                Operation::DistinctOriginEvents,
            ),
            (
                "total-deliveries",
                Measure::TotalDeliveries,
                Operation::AllDistinctEvents,
            ),
        ] {
            let resolved = load(name, None).await.unwrap();
            assert_eq!(resolved.measure, measure);
            assert_eq!(compile(measure, &resolved.expression).unwrap(), expected);
            assert_eq!(
                resolved.sources.metric.logical_path,
                resolved.definition.path
            );
            assert_eq!(
                resolved.sources.attester.sha256,
                crate::admission::digest(ATTESTER)
            );
            assert_eq!(
                resolved.sources.model.contributor.path,
                "semantic-model.yaml"
            );
            assert_eq!(
                resolved.sources.model.logical_path,
                "nested/bundle/semantic-model.yaml"
            );
            assert_eq!(resolved.stale_after, None);
        }
    }

    #[tokio::test]
    async fn definition_rejects_inconsistent_binding_and_ambiguous_sources() {
        let metric =
            std::str::from_utf8(fixture_file("metrics/new-deliveries.md").unwrap()).unwrap();
        let computation =
            std::str::from_utf8(fixture_file("computations/new-deliveries.md").unwrap()).unwrap();
        for (file, replacement) in [
            (
                "metrics/new-deliveries.md",
                metric.replace(
                    "../computations/new-deliveries.md",
                    "../computations/total-deliveries.md",
                ),
            ),
            (
                "metrics/new-deliveries.md",
                metric.replace(
                    "# Computation",
                    "# Computation\n\n[ambiguous](/computations/total-deliveries.md)",
                ),
            ),
            (
                "metrics/new-deliveries.md",
                metric.replace("type: Metric", "type: Metric\ntype: Metric"),
            ),
            (
                "computations/new-deliveries.md",
                computation.replace(
                    "runtime: veoveo-sim-delivery-v2",
                    "runtime: veoveo-sim-delivery-v2\nRuntime: unknown",
                ),
            ),
            (
                "computations/new-deliveries.md",
                computation.replace("unit: deliveries", "unit: metres"),
            ),
            (
                "computations/new-deliveries.md",
                computation.replace("/semantic-model.yaml", "https://example.invalid/model"),
            ),
            (
                "semantic-model.yaml",
                EXPECTED_MODEL.replace("THEN event_id", "THEN history_run_id"),
            ),
            (
                "semantic-model.yaml",
                EXPECTED_MODEL.replace(
                    "primary_key: [history_run_id, event_id]",
                    "primary_key: [event_id]",
                ),
            ),
            (
                "mapping.yaml",
                EXPECTED_MAPPING.replace(
                    "DELIVERY_HISTORY.origin_run_id",
                    "DELIVERY_HISTORY.history_run_id",
                ),
            ),
            (
                "mapping.yaml",
                EXPECTED_MAPPING.replace("children:", "flattened:"),
            ),
            (
                "ontology.yaml",
                EXPECTED_ONTOLOGY.replace("ManyToOne", "OneToOne"),
            ),
            (
                "references/attesters/delivery.mjs",
                "export const unrelated = true;".to_owned(),
            ),
            (
                "references/execute-delivery.md",
                "unreviewed instructions".to_owned(),
            ),
        ] {
            assert!(
                matches!(
                    load("new-deliveries", Some((file, replacement))).await,
                    Err(Failure::Unsupported)
                ),
                "{file}"
            );
        }
        let unrelated = metric.replace(
            "type: Metric",
            "type: Metric\ncustom_annotation: {review: pending}",
        );
        assert!(
            load(
                "new-deliveries",
                Some(("metrics/new-deliveries.md", unrelated))
            )
            .await
            .is_ok()
        );
    }

    #[test]
    fn local_bundle_references_cannot_escape_or_rebase() {
        assert_eq!(
            resolve_path(
                "project",
                "project/metrics/new-deliveries.md",
                "../semantic-model.yaml"
            )
            .unwrap(),
            "project/semantic-model.yaml"
        );
        assert_eq!(
            resolve_path(
                "project",
                "project/metrics/new-deliveries.md",
                "/semantic-model.yaml"
            )
            .unwrap(),
            "project/semantic-model.yaml"
        );
        for path in [
            "../../etc/key",
            "//other/file",
            "https://other/file",
            "/%2fetc/key",
            "/a?x",
            "/a#b",
        ] {
            assert!(
                resolve_path("project", "project/metrics/new-deliveries.md", path).is_err(),
                "{path}"
            );
        }
    }

    #[tokio::test]
    async fn freshness_normalizes_earliest_deadline_and_refuses_stale_at_boundary() {
        let index = std::str::from_utf8(fixture_file("index.md").unwrap()).unwrap();
        let with_deadline = |deadline: &str| {
            index.replace(
                "okf_version:",
                &format!("stale_after: {deadline}\nokf_version:"),
            )
        };
        let resolved = load(
            "new-deliveries",
            Some(("index.md", with_deadline("\"2099-12-12\""))),
        )
        .await
        .unwrap();
        let deadline = resolved.stale_after.as_deref();
        assert_eq!(deadline, Some("2099-12-12T00:00:00.000000000Z"));
        let boundary = DateTime::parse_from_rfc3339(deadline.unwrap())
            .unwrap()
            .with_timezone(&Utc);
        assert!(require_fresh(deadline, boundary - chrono::Duration::nanoseconds(1)).is_ok());
        assert!(matches!(
            require_fresh(deadline, boundary),
            Err(Failure::Stale)
        ));
        for deadline in ["\"bad\"", "\"2099-02-30\""] {
            assert!(matches!(
                load(
                    "new-deliveries",
                    Some(("index.md", with_deadline(deadline)))
                )
                .await,
                Err(Failure::Unsupported)
            ));
        }
        assert!(matches!(
            load(
                "new-deliveries",
                Some(("index.md", with_deadline("\"2000-01-01\"")))
            )
            .await,
            Err(Failure::Stale)
        ));
        for deadline in ["null", "\"\""] {
            assert_eq!(
                load(
                    "new-deliveries",
                    Some(("index.md", with_deadline(deadline)))
                )
                .await
                .unwrap()
                .stale_after,
                None
            );
        }
        let offset = parse_freshness(Some(&Value::String("2099-12-12T01:00:00+01:00".into())))
            .unwrap()
            .unwrap();
        assert_eq!(offset, boundary);
    }
}
