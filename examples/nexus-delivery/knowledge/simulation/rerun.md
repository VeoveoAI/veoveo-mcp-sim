---
type: Concept
title: Rerun
description: A fresh execution and native history using admitted inputs.
tags: [simulation, lineage]
status: draft
sources:
  - id: native-rerun
    resource: https://github.com/VeoveoAI/veoveo-mcp-sim/blob/3e8b21be77889db92618907eed19679effd23aef/crates/veoveo-mcp-sim/DESIGN.md#rerun-fork-and-act
    title: Native fork and rerun semantics
  - id: delivery
    resource: /simulation/delivery.md
    title: Delivery
---

# Definition

Running again starts a new Task, physical world and native root at tick zero.
Sim admits the selected source and records lineage to the earlier report.
Reopening a recording for replay leaves the execution and its history as
recorded.[^native-rerun]

A [delivery](delivery.md) in a rerun has its own origin and native receipt
identity, even if it matches an earlier observation and arrival tick. A
[fork](fork.md) instead inherits the selected native prefix.[^delivery]

In a fresh rerun, [new deliveries](../metrics/new-deliveries.md) and
[total deliveries](../metrics/total-deliveries.md) agree through every
authorized observation point.

[^native-rerun]: Sim admission and lineage for run again, fork and replay.
[^delivery]: Delivery identity and origin.
