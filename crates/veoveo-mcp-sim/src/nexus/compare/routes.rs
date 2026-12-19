//! A small, recording-bound view of the decisions behind the trajectories.
use super::super::{
    economy::{AppliedMove, RouteOrigin},
    fork,
    physics::{AuthoredDisposition, AuthoredReroute, RouteRefusal, authored_reroute_id},
};
use crate::api::{
    RunInspection,
    live::REROUTES_PER_SOURCE,
    replay::{Replay, route_run},
};
use anyhow::{Result, ensure};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

const WINDOW_SIDE: usize = 4;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RecordedDecisions {
    #[serde(default)]
    authored_reroutes: Vec<AuthoredReroute>,
    #[serde(default)]
    native_moves: Vec<AppliedMove>,
    #[serde(default)]
    refused_reroutes: Vec<RouteRefusal>,
}

pub(super) struct History {
    facts: RecordedDecisions,
    decisions: Vec<Decision>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
enum Source {
    Rhai,
    Caller,
    NativeMove,
}

#[derive(Clone, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
struct Decision {
    tick: u32,
    entity: String,
    destination_xz_m: [f32; 2],
    source: Source,
    #[serde(skip_serializing_if = "Option::is_none")]
    source_tick: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    effective_tick: Option<u32>,
    outcome: AuthoredDisposition,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    reason: Option<String>,
}

#[derive(Default, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct Window {
    omitted_before: usize,
    omitted_after: usize,
    decisions: Vec<Decision>,
}

impl History {
    pub(super) fn read(report: &RunInspection, replay: &Replay, bytes: &[u8]) -> Result<Self> {
        // The caller has already checked the complete recording digest and size.
        // This projection decodes only the typed decisions and skips pose samples.
        let facts: RecordedDecisions = serde_json::from_slice(bytes)?;
        fork::verify_native_moves(report, replay, &facts.native_moves)?;
        let decisions = decisions(replay, &facts)?;
        Ok(Self { facts, decisions })
    }

    pub(super) fn verify_prefix(
        &self,
        child: &Self,
        parent_replay: &Replay,
        child_replay: &Replay,
        fork_tick: u32,
    ) -> Result<()> {
        ensure!(
            child_replay.route_ancestors == fork::prefix_lineage(parent_replay, fork_tick)
                && self
                    .facts
                    .authored_reroutes
                    .iter()
                    .take_while(|action| action.source_tick < fork_tick)
                    .eq(child
                        .facts
                        .authored_reroutes
                        .iter()
                        .take_while(|action| action.source_tick < fork_tick))
                && self
                    .facts
                    .refused_reroutes
                    .iter()
                    .filter(|entry| entry.requested_tick < fork_tick)
                    .eq(child
                        .facts
                        .refused_reroutes
                        .iter()
                        .filter(|entry| entry.requested_tick < fork_tick))
                && pending_at(&self.facts.authored_reroutes, fork_tick)
                    == pending_at(&child.facts.authored_reroutes, fork_tick),
            "the retained route decision prefix disagrees"
        );
        let inherited = |event: &&AppliedMove| event.effective_tick <= fork_tick;
        ensure!(
            serde_json::to_vec(
                &self
                    .facts
                    .native_moves
                    .iter()
                    .take_while(inherited)
                    .collect::<Vec<_>>()
            )? == serde_json::to_vec(
                &child
                    .facts
                    .native_moves
                    .iter()
                    .take_while(inherited)
                    .collect::<Vec<_>>()
            )?,
            "the retained native move prefix disagrees"
        );
        Ok(())
    }

    pub(super) fn first_difference(&self, child: &Self, fork_tick: u32, last: u32) -> Option<u32> {
        let suffix = |rows: &[Decision]| {
            let start = rows.partition_point(|decision| decision.tick <= fork_tick);
            let end = rows.partition_point(|decision| decision.tick <= last);
            start..end
        };
        let mut parent = self.decisions[suffix(&self.decisions)].iter();
        let mut child = child.decisions[suffix(&child.decisions)].iter();
        loop {
            match (parent.next(), child.next()) {
                (Some(before), Some(after)) if before == after => {}
                (Some(before), Some(after)) => return Some(before.tick.min(after.tick)),
                (Some(before), None) => return Some(before.tick),
                (None, Some(after)) => return Some(after.tick),
                (None, None) => return None,
            }
        }
    }

    pub(super) fn window(&self, tick: u32) -> Window {
        let middle = self
            .decisions
            .partition_point(|decision| decision.tick < tick);
        let start = middle.saturating_sub(WINDOW_SIDE);
        let end = (middle + WINDOW_SIDE).min(self.decisions.len());
        Window {
            omitted_before: start,
            omitted_after: self.decisions.len() - end,
            decisions: self.decisions[start..end].to_vec(),
        }
    }
}

fn pending_at(actions: &[AuthoredReroute], tick: u32) -> Option<(&str, [f32; 2])> {
    actions
        .binary_search_by_key(&tick, |action| action.source_tick)
        .ok()
        .map(|index| {
            let action = &actions[index];
            (action.entity.as_str(), action.destination_xz_m)
        })
}

fn decisions(replay: &Replay, facts: &RecordedDecisions) -> Result<Vec<Decision>> {
    let last = replay.last_tick();
    let actions = &facts.authored_reroutes;
    ensure!(
        actions.len() <= last as usize
            && actions
                .windows(2)
                .all(|pair| pair[0].source_tick < pair[1].source_tick),
        "the recorded Rhai decisions are out of order"
    );
    let receipts = replay
        .reroutes
        .iter()
        .map(|route| (route.command_id, route))
        .collect::<BTreeMap<_, _>>();
    let script_ids = actions
        .iter()
        .filter(|action| action.disposition == AuthoredDisposition::Applied)
        .map(|action| action.command_id)
        .collect::<BTreeSet<_>>();
    let native_ids = facts
        .native_moves
        .iter()
        .filter(|event| event.origin == RouteOrigin::Native)
        .filter_map(|event| event.reroute.as_ref().map(|route| route.command_id))
        .collect::<BTreeSet<_>>();
    let mut caller_by_tick = BTreeMap::new();
    let mut rows = Vec::with_capacity(actions.len() + receipts.len());
    for route in &replay.reroutes {
        if script_ids.contains(&route.command_id) {
            ensure!(
                route.origin == RouteOrigin::Script,
                "route decision origin differs from its acknowledgement"
            );
            ensure!(
                !native_ids.contains(&route.command_id),
                "a native move claims a Rhai acknowledgement"
            );
            continue;
        }
        ensure!(
            route.origin != RouteOrigin::Script
                && (route.origin == RouteOrigin::Native) == native_ids.contains(&route.command_id)
                && caller_by_tick.insert(route.effective_tick, route).is_none()
                && caller_by_tick.len() <= REROUTES_PER_SOURCE,
            "the recording contains too many caller reroutes"
        );
        rows.push(Decision {
            tick: route.effective_tick,
            entity: route.entity.clone(),
            destination_xz_m: route.destination_xz_m,
            source: if route.origin == RouteOrigin::Native && native_ids.contains(&route.command_id)
            {
                Source::NativeMove
            } else {
                Source::Caller
            },
            source_tick: None,
            effective_tick: Some(route.effective_tick),
            outcome: AuthoredDisposition::Applied,
            reason: None,
        });
    }

    let mut applied = 0;
    for action in actions {
        let source = action.source_tick;
        ensure!(
            (1..=last).contains(&source),
            "a Rhai decision has no source tick"
        );
        let next = source + 1;
        let receipt = receipts.get(&action.command_id);
        let superseded = caller_by_tick.get(&next).is_some_and(|caller| {
            caller.entity == action.entity || caller.command_id == action.command_id
        }) || receipt.is_some_and(|earlier| earlier.effective_tick < next);
        ensure!(
            action.run == route_run(&replay.route_ancestors, replay.invocation, next)
                && action.command_id == authored_reroute_id(action.run, source)
                && replay
                    .vehicles
                    .iter()
                    .any(|vehicle| vehicle.entity == action.entity)
                && action
                    .destination_xz_m
                    .into_iter()
                    .all(super::super::in_arena)
                && match action.disposition {
                    AuthoredDisposition::Applied =>
                        next <= last
                            && !superseded
                            && applied < REROUTES_PER_SOURCE
                            && receipt.is_some_and(|route| route.effective_tick == next
                                && route.run == action.run
                                && route.entity == action.entity
                                && route.destination_xz_m == action.destination_xz_m),
                    AuthoredDisposition::Superseded => next <= last && superseded,
                    AuthoredDisposition::LimitReached =>
                        next <= last && !superseded && applied == REROUTES_PER_SOURCE,
                    AuthoredDisposition::RunFinished => source == last,
                    AuthoredDisposition::Refused =>
                        next <= last
                            && action
                                .reason
                                .as_ref()
                                .is_some_and(|reason| !reason.is_empty())
                            && receipt.is_none_or(|route| route.origin != RouteOrigin::Script),
                },
            "a recorded Rhai decision disagrees with its route outcome"
        );
        let effective_tick = (action.disposition == AuthoredDisposition::Applied).then_some(next);
        applied += usize::from(effective_tick.is_some());
        rows.push(Decision {
            tick: next.min(last),
            entity: action.entity.clone(),
            destination_xz_m: action.destination_xz_m,
            source: Source::Rhai,
            source_tick: Some(source),
            effective_tick,
            outcome: action.disposition,
            reason: action.reason.clone(),
        });
    }
    let mut refused_ids = BTreeSet::new();
    ensure!(
        facts.refused_reroutes.len() <= REROUTES_PER_SOURCE,
        "too many refused route requests"
    );
    for refusal in &facts.refused_reroutes {
        ensure!(
            refusal.origin == RouteOrigin::Caller
                && refusal.requested_tick < last
                && refused_ids.insert(refusal.request.command_id)
                && !receipts.contains_key(&refusal.request.command_id)
                && !refusal.reason.is_empty()
                && refusal.reason.len() <= 256,
            "invalid refused route decision"
        );
        rows.push(Decision {
            tick: refusal.requested_tick + 1,
            entity: refusal.request.entity.clone(),
            destination_xz_m: refusal.request.destination_xz_m,
            source: Source::Caller,
            source_tick: Some(refusal.requested_tick),
            effective_tick: None,
            outcome: AuthoredDisposition::Refused,
            reason: Some(refusal.reason.clone()),
        });
    }
    rows.sort_by(|a, b| (a.tick, a.source, &a.entity).cmp(&(b.tick, b.source, &b.entity)));
    Ok(rows)
}
