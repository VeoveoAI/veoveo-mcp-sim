//! Recreate the parent's real execution prefix before publishing a child.
use super::*;
use crate::{
    api::live::ForkFailure,
    nexus::{
        fork::{Evidence, prefix_lineage},
        ledger::ObservationEvent,
    },
};
use std::{
    fs::File,
    io::{BufRead, BufReader},
    sync::OnceLock,
};
use tokio::sync::oneshot;
use veoveo_types::TaskId;

static EXECUTABLE: OnceLock<Option<[u8; 32]>> = OnceLock::new();

pub(super) struct ForkDevice<'a> {
    tick: u32,
    initial_point: bool,
    parent_device: &'a SimDigest,
}

pub(super) fn open_for_device<T>(
    fork: Option<ForkDevice<'_>>,
    actual_device: Option<&SimDigest>,
    open: impl FnOnce() -> Result<T>,
) -> Result<T> {
    if let Some(fork) = fork {
        if fork.tick == 0 {
            ensure!(
                fork.initial_point,
                "the selected point is not the initial native point"
            );
        } else if actual_device != Some(fork.parent_device) {
            return Err(ForkFailure::IncompatibleContinuation.into());
        }
    }
    open()
}

fn verify_initial_frame(
    actual_initial: Option<&ObservationFrame>,
    parent_initial: &ObservationFrame,
) -> Result<()> {
    ensure!(
        actual_initial == Some(parent_initial),
        "the reconstructed initial state differs from the parent"
    );
    Ok(())
}

pub(super) fn continuation_id(backend: &WebGpu) -> Option<SimDigest> {
    let executable = EXECUTABLE
        .get_or_init(|| {
            let mut file = BufReader::new(File::open(std::env::current_exe().ok()?).ok()?);
            let mut hash = Sha256::new();
            loop {
                let bytes = file.fill_buf().ok()?;
                if bytes.is_empty() {
                    return Some(hash.finalize().into());
                }
                let length = bytes.len();
                hash.update(bytes);
                file.consume(length);
            }
        })
        .as_ref()?;
    let mut hash = Sha256::new();
    hash.update(b"veoveo-nexus-physical-continuation\0");
    hash.update(executable);
    hash.update(format!("{:?}", backend.device().adapter_info()).as_bytes());
    hex::encode(hash.finalize()).try_into().ok()
}

impl Simulation {
    #[cfg(test)]
    pub(super) fn continue_from(
        loaded: Loaded,
        task: TaskId,
        store_path: &Path,
        stop: &CancellationToken,
        parent: Evidence,
    ) -> Result<Self> {
        Self::continue_at(loaded, task, store_path, stop, parent, None)
    }

    pub(super) fn continue_at(
        loaded: Loaded,
        task: TaskId,
        store_path: &Path,
        stop: &CancellationToken,
        parent: Evidence,
        browser: Option<(crate::nexus::browser::Session, SimDigest)>,
    ) -> Result<Self> {
        ensure!(
            loaded.scenario.ground == parent.recording.ground,
            "the retained parent ground differs from the scenario"
        );
        let scratch =
            tempfile::tempdir_in(store_path.parent().context("missing child run directory")?)?;
        let boundary = parent.binding.tick;
        let mut world = Self::open(
            loaded,
            parent.binding.parent_task,
            &scratch.path().join("prefix.redb"),
            browser,
            Some(ForkDevice {
                tick: boundary,
                initial_point: parent.point.step == 0,
                parent_device: &parent.continuation_id,
            }),
        )?;
        verify_initial_frame(world.recording.frames.first(), parent.recording.frame(0))?;
        world.recording.route_ancestors = parent.recording.route_ancestors.clone();
        let moves = parent
            .moves
            .iter()
            .take_while(|event| event.effective_tick <= boundary)
            .cloned()
            .collect::<Vec<_>>();
        let caller_changes = parent
            .recording
            .reroutes
            .iter()
            .filter(|change| {
                change.effective_tick <= boundary
                    && !moves.iter().any(|event| {
                        event.origin == economy::RouteOrigin::Native
                            && event.reroute.as_ref() == Some(*change)
                    })
                    && !parent.authored.iter().any(|authored| {
                        authored.disposition == AuthoredDisposition::Applied
                            && authored.run == change.run
                            && authored.command_id == change.command_id
                    })
            })
            .collect::<Vec<_>>();
        let unchanged_prefix = caller_changes.is_empty() && moves.is_empty();
        let mut next = caller_changes.into_iter().peekable();
        let mut next_move = moves
            .iter()
            .filter(|event| event.origin == economy::RouteOrigin::Native)
            .peekable();
        for tick in 1..=boundary {
            ensure!(
                !stop.is_cancelled() && !world.finished(),
                "the physical prefix could not reach the selected point"
            );
            if next_move
                .peek()
                .is_some_and(|event| event.effective_tick == tick)
            {
                let expected = next_move.next().context("missing retained native move")?;
                let mut request = expected.request.clone();
                request.point = world.ledger.head()?.into();
                ensure!(
                    request.point.point().step == expected.request.point.point().step,
                    "the reconstructed native move predecessor differs from the parent"
                );
                let prepared = world
                    .prepare_move(request)
                    .map_err(|_| anyhow::anyhow!("the reconstructed native move was refused"))?;
                let actual = world
                    .advance_with_move(None, Some(prepared))?
                    .context("the reconstructed native move was not recorded")?;
                ensure!(
                    actual.point.point().step == expected.point.point().step
                        && actual.effective_tick == expected.effective_tick
                        && same_optional_route(actual.reroute.as_ref(), expected.reroute.as_ref())
                        && serde_json::to_vec(&actual.receipt)?
                            == serde_json::to_vec(&expected.receipt)?,
                    "the reconstructed native move receipt differs from the parent"
                );
            } else if next
                .peek()
                .is_some_and(|change| change.effective_tick == tick)
            {
                let expected = next.next().context("missing retained caller change")?;
                let (reply, mut received) = oneshot::channel();
                world.advance(Some(Command {
                    request: RerouteVehicle {
                        run: expected.run,
                        command_id: expected.command_id,
                        entity: expected.entity.clone(),
                        destination_xz_m: expected.destination_xz_m,
                    },
                    reply,
                }))?;
                ensure!(
                    received
                        .try_recv()
                        .ok()
                        .and_then(|result| result.ok())
                        .as_ref()
                        .is_some_and(|actual| same_route(actual, expected)),
                    "the reconstructed caller control differs from the parent"
                );
            } else {
                if unchanged_prefix {
                    world.fill_browser_window(boundary)?;
                }
                world.advance(None)?;
            }
            ensure!(
                world.recording.frames.last() == Some(parent.recording.frame(tick)),
                "the reconstructed physics differs from the parent at tick {tick}"
            );
        }
        let inherited = parent
            .observations
            .iter()
            .take_while(|delivery| delivery.tick <= boundary)
            .cloned()
            .collect::<Vec<_>>();
        ensure!(
            !world.finished()
                && world.issued_tick == boundary
                && next.peek().is_none()
                && next_move.peek().is_none()
                && parent.point.step == world.ledger.head()?.step
                && observation_facts(&world.recording.observations)?
                    == observation_facts(&inherited)?
                && same_moves(&world.recording.native_moves, &moves)?
                && same_routes(
                    &world.recording.reroutes,
                    parent
                        .recording
                        .reroutes
                        .iter()
                        .take_while(|change| change.effective_tick <= boundary)
                )
                && same_authored(
                    &world.recording.authored_reroutes,
                    parent
                        .authored
                        .iter()
                        .take_while(|action| action.source_tick < boundary)
                ),
            "the reconstructed events differ from the parent at the selected physical boundary"
        );
        world.ledger = Ledger::fork(
            store_path,
            task,
            &parent,
            &inherited,
            &moves,
            &world.economics,
            &world
                .economics
                .native_world(world.recording.input_digests.world.clone()),
        )?;
        world.recording.native_head = world.ledger.head()?;
        world.recording.observations = inherited;
        world.recording.native_moves = moves;
        world.recording.reroutes = parent
            .recording
            .reroutes
            .iter()
            .take_while(|route| route.effective_tick <= boundary)
            .cloned()
            .collect();
        world.recording.authored_reroutes = parent
            .authored
            .iter()
            .take_while(|route| route.source_tick < boundary)
            .cloned()
            .collect();
        world.recording.refused_reroutes = parent
            .refused
            .iter()
            .filter(|route| route.requested_tick < boundary)
            .cloned()
            .collect();
        world.recording.route_ancestors = prefix_lineage(&parent.recording, boundary);
        world.recording.invocation = task;
        if let Some(ScheduledReroute {
            source_tick,
            request,
            ..
        }) = world.pending_reroute.take()
        {
            let route = AuthoredRoute {
                entity: request.entity,
                destination_xz_m: request.destination_xz_m,
            };
            world.pending_reroute = Some(ScheduledReroute::new(
                task,
                source_tick,
                world.ledger.head()?.into(),
                route,
            ));
        }
        Ok(world)
    }
}

fn observation_facts(observations: &[ObservationEvent]) -> Result<Vec<u8>> {
    let ordered = observations
        .iter()
        .map(|fact| (&fact.entity, fact.tick, &fact.receipt))
        .collect::<Vec<_>>();
    Ok(serde_json::to_vec(&ordered)?)
}

fn same_moves(actual: &[economy::AppliedMove], expected: &[economy::AppliedMove]) -> Result<bool> {
    if actual.len() != expected.len() {
        return Ok(false);
    }
    for (a, b) in actual.iter().zip(expected) {
        let mut request = a.request.clone();
        request.point = b.request.point;
        if request != b.request
            || a.request.point.point().step != b.request.point.point().step
            || a.point.point().step != b.point.point().step
            || a.origin != b.origin
            || a.effective_tick != b.effective_tick
            || !same_optional_route(a.reroute.as_ref(), b.reroute.as_ref())
            || serde_json::to_vec(&a.receipt)? != serde_json::to_vec(&b.receipt)?
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn same_route(actual: &AppliedReroute, expected: &AppliedReroute) -> bool {
    let steps = |route: &AppliedReroute| {
        route
            .source_point
            .parse::<axionomy_studio_api::PointId>()
            .ok()
            .map(|point| point.point().step)
    };
    let mut actual = actual.clone();
    if steps(&actual).is_none() || steps(&actual) != steps(expected) {
        return false;
    }
    actual.source_point = expected.source_point.clone();
    actual == *expected
}
fn same_optional_route(actual: Option<&AppliedReroute>, expected: Option<&AppliedReroute>) -> bool {
    match (actual, expected) {
        (None, None) => true,
        (Some(a), Some(b)) => same_route(a, b),
        _ => false,
    }
}
fn same_routes<'a>(
    actual: &[AppliedReroute],
    expected: impl Iterator<Item = &'a AppliedReroute>,
) -> bool {
    let expected = expected.collect::<Vec<_>>();
    actual.len() == expected.len() && actual.iter().zip(expected).all(|(a, b)| same_route(a, b))
}
fn same_authored<'a>(
    actual: &[AuthoredReroute],
    expected: impl Iterator<Item = &'a AuthoredReroute>,
) -> bool {
    let expected = expected.collect::<Vec<_>>();
    actual.len() == expected.len()
        && actual.iter().zip(expected).all(|(a, b)| {
            let mut a = a.clone();
            if a.source_point.point().step != b.source_point.point().step {
                return false;
            }
            a.source_point = b.source_point;
            a == *b
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cross_location_requires_the_exact_unstepped_native_and_physical_state() {
        let native = crate::admission::digest(b"native WebGPU");
        let browser = crate::admission::digest(b"browser WebGPU");
        let parent = ObservationFrame {
            tick: 0,
            poses: Vec::new(),
            part_poses: Vec::new(),
        };
        let boundary = |initial_point| ForkDevice {
            tick: 0,
            initial_point,
            parent_device: &native,
        };
        let changed = ObservationFrame {
            tick: 1,
            ..parent.clone()
        };
        assert!(
            open_for_device(Some(boundary(true)), Some(&browser), || {
                verify_initial_frame(Some(&parent), &parent)
            })
            .is_ok()
        );
        assert!(
            open_for_device::<()>(Some(boundary(false)), Some(&browser), || {
                panic!("a noninitial native point must not open at tick zero")
            })
            .is_err()
        );
        assert!(
            open_for_device(Some(boundary(true)), Some(&browser), || {
                verify_initial_frame(Some(&changed), &parent)
            })
            .is_err()
        );
    }

    #[test]
    fn a_stepped_profile_mismatch_refuses_before_opening_either_solver() {
        let parent = crate::admission::digest(b"parent executable and profile");
        let changed = crate::admission::digest(b"different executable or profile");
        let boundary = || ForkDevice {
            tick: 12,
            initial_point: false,
            parent_device: &parent,
        };
        for actual in [None, Some(&changed)] {
            let error = open_for_device::<()>(Some(boundary()), actual, || {
                panic!("a refused solver must not open or send a world")
            })
            .unwrap_err();
            assert_eq!(
                error.downcast_ref::<ForkFailure>(),
                Some(&ForkFailure::IncompatibleContinuation)
            );
        }
        assert_eq!(
            open_for_device(Some(boundary()), Some(&parent), || Ok(12)).unwrap(),
            12
        );
    }
}
