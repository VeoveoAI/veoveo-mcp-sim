---
type: Metric
title: New deliveries
description: Distinct accepted deliveries originating in the selected run.
tags: [simulation, delivery, metric]
status: draft
sources:
  - id: delivery
    resource: /simulation/delivery.md
    title: Delivery
  - id: fork
    resource: /simulation/fork.md
    title: Fork
  - id: measure
    resource: /semantic-model.yaml
    title: Delivery history measures
---

# Computation

[New deliveries computation](../computations/new-deliveries.md)

# Definition

Select one run history through the requested verified native point. Count the
distinct accepted [delivery events](../simulation/delivery.md) whose originating
simulation run is that selected run. A [fork](../simulation/fork.md) can contain
older deliveries, which belong to their own originating runs.[^delivery][^fork]

The formal `new_deliveries` measure is in the [semantic model](../semantic-model.yaml).
It counts events with equal origin and history identifiers after selecting the
history.[^measure] Its unit is deliveries. Use
[total deliveries](total-deliveries.md) to include inherited events.

An empty verified history contributes zero. If source permissions or missing
native evidence prevent determining complete membership or an event's origin,
the result is unavailable as a complete count. The measure requires an
authorized native evidence projection and does not execute against a live table
in this bundle.

[^delivery]: Delivery identity and origin.
[^fork]: Fork inheritance.
[^measure]: Dataset-scoped measure and its expected input grain.
