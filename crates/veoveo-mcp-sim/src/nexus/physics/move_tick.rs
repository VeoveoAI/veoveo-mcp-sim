//! A native authored move is committed after a real solver step.
use super::*;
use crate::nexus::{
    economy::{ApplyMove, MAX_APPLIED_MOVES},
    live::MoveReply,
};
use rmcp::ErrorData;

pub(super) struct PreparedMove {
    pub request: ApplyMove,
    pub effect: Option<RerouteVehicle>,
}

impl Simulation {
    pub(super) fn move_tick(&mut self, request: ApplyMove, reply: MoveReply) -> Result<()> {
        if reply.is_closed() {
            return self.advance(None);
        }
        if let Some(earlier) = self
            .recording
            .native_moves
            .iter()
            .find(|move_| move_.request.command_id == request.command_id)
        {
            let result = if earlier.request == request {
                Ok(earlier.clone())
            } else {
                Err(refused(
                    "the command ID already names a different native move",
                ))
            };
            let _ = reply.send(result);
            return self.advance(None);
        }
        let prepared = match self.prepare_move(request) {
            Ok(prepared) => prepared,
            Err(error) => {
                let _ = reply.send(Err(error));
                return self.advance(None);
            }
        };
        let receipt = self
            .advance_with_move(None, Some(prepared))?
            .context("the solver did not acknowledge the native move")?;
        let _ = reply.send(Ok(receipt));
        Ok(())
    }

    pub(super) fn prepare_move(&self, request: ApplyMove) -> Result<PreparedMove, ErrorData> {
        let unavailable = || refused("no live native moves are available for this run");
        let authored = self
            .economics
            .as_ref()
            .filter(|_| {
                !self.recording.route_ancestors.is_empty()
                    && request.run
                        == route_run(
                            &self.recording.route_ancestors,
                            self.recording.invocation,
                            self.tick + 1,
                        )
            })
            .ok_or_else(unavailable)?;
        if self.recording.native_moves.len() == MAX_APPLIED_MOVES {
            return Err(refused("the simulation reached its native move limit"));
        }
        if self
            .recording
            .reroutes
            .iter()
            .any(|reroute| reroute.command_id == request.command_id)
        {
            return Err(refused("the command ID already names a reroute"));
        }
        let head = self.ledger.head().map_err(|_| unavailable())?;
        if request.point.point() != head {
            return Err(refused("the native point advanced; read the current moves"));
        }
        let engine = self.ledger.engine().map_err(|_| unavailable())?;
        let rovers = self
            .vehicles
            .iter()
            .map(|vehicle| super::super::ledger::account(&vehicle.layout.entity))
            .collect::<Result<Vec<_>>>()
            .map_err(|_| unavailable())?;
        let effect = authored
            .check(&engine, &request, &rovers)
            .map_err(|failure| {
                let reason = failure.message().to_owned();
                if failure.status() == 500 {
                    unavailable()
                } else {
                    ErrorData::invalid_request(reason, serde_json::to_value(failure.refused()).ok())
                }
            })?;
        let effect = match effect {
            Some(route) => {
                if self.caller_reroutes == REROUTES_PER_SOURCE
                    || !self.vehicles.iter().any(|vehicle| {
                        vehicle.layout.entity == route.entity
                            && vehicle.layout.delivered_tick.is_none()
                    })
                {
                    return Err(refused(
                        "the authored route cannot apply to the current rover",
                    ));
                }
                Some(RerouteVehicle {
                    run: request.run,
                    command_id: request.command_id,
                    entity: route.entity,
                    destination_xz_m: route.destination_xz_m,
                })
            }
            None => None,
        };
        Ok(PreparedMove { request, effect })
    }
}

fn refused(message: &'static str) -> ErrorData {
    ErrorData::invalid_request(message, None)
}
