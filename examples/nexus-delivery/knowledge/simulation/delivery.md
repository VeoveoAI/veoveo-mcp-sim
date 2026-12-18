---
type: Concept
title: Delivery
description: A qualifying observed delivery backed by its native receipt.
tags: [simulation, delivery, evidence]
status: draft
sources:
  - id: native-history
    resource: https://github.com/VeoveoAI/veoveo-mcp-sim/blob/3e8b21be77889db92618907eed19679effd23aef/crates/veoveo-mcp-sim/DESIGN.md#native-history-and-outputs
    title: Native history and outputs
  - id: native-ledger
    resource: https://github.com/VeoveoAI/veoveo-mcp-sim/blob/3e8b21be77889db92618907eed19679effd23aef/crates/veoveo-mcp-sim/src/nexus/ledger.rs
    title: Delivery ledger and inherited references
  - id: ontology
    resource: /ontology.yaml
    title: DeliveryHistory ontology
---

# Definition

A delivery is accepted when Sim determines that the measured observation
qualifies and Axionomy commits the delivery exchange. The event binds the
entity and observed tick to the native point and receipt. A retry of an
already committed event with the same observation recovers that receipt.[^native-history]

The originating simulation's native Task, its delivery event reference and the
verified receipt point establish the event's identity within the installation
and provider. An inherited entry in a child's history retains the same native
point and observation even though the child's store has a new reference under
its own Task. An independent [rerun](rerun.md) can produce a different event at
the same measured tick.[^native-ledger]

# Relationships

The formal type is `vv:Delivery` in the [ontology](../ontology.yaml). It has
one originating simulation run, and it may appear in several histories.
The [mapping](../mapping.yaml) binds those relationships separately.[^ontology]

- [Fork](fork.md) describes inheritance of an accepted event.
- [New deliveries](../metrics/new-deliveries.md) counts events by origin.
- [Total deliveries](../metrics/total-deliveries.md) counts events by history membership.

[^native-history]: Sim native history and outputs.
[^native-ledger]: Native binding of delivery observations, events and receipt points.
[^ontology]: Scoped origin and history relationships in the formal model.
