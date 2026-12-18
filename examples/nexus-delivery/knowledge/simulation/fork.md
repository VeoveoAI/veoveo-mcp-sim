---
type: Concept
title: Fork
description: A child simulation that inherits a selected verified prefix.
tags: [simulation, lineage]
status: draft
sources:
  - id: native-fork
    resource: https://github.com/VeoveoAI/veoveo-mcp-sim/blob/3e8b21be77889db92618907eed19679effd23aef/crates/veoveo-mcp-sim/DESIGN.md#rerun-fork-and-act
    title: Native fork and rerun semantics
  - id: delivery
    resource: /simulation/delivery.md
    title: Delivery
---

# Definition

A fork begins a new simulation run by reconstructing the measured prefix
through a verified parent point. The inherited delivery receipts and commands
keep their ancestor identities. The child can generate its own events after
that boundary. Access to the reports, recordings, native history and admitted
inputs is checked at their owners.[^native-fork]

A [delivery](delivery.md) in the prefix appears in the child history with its
original origin. A second-generation fork preserves that origin even when the
immediate parent inherited the same event.[^delivery]

Use [total deliveries](../metrics/total-deliveries.md) for the selected history
and [new deliveries](../metrics/new-deliveries.md) for events originating there.
A [rerun](rerun.md) starts a fresh history.

[^native-fork]: Sim's selection of a native point, reconstruction and receipt inheritance.
[^delivery]: Delivery identity and lineage.
