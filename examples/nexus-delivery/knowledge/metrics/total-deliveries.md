---
type: Metric
title: Total deliveries
description: Distinct accepted deliveries present in the selected history.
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

[Total deliveries computation](../computations/total-deliveries.md)

# Definition

Select one run history through the requested verified native point. Count
distinct accepted [delivery events](../simulation/delivery.md) in it, including
the events inherited through any [fork](../simulation/fork.md).[^delivery][^fork]

The formal `total_deliveries` measure is in the [semantic model](../semantic-model.yaml).
It counts distinct event identifiers after selecting the history.[^measure]
Its unit is deliveries. Use [new deliveries](new-deliveries.md) to restrict
the count to events originating in this run.

An empty verified history contributes zero. Missing or inaccessible evidence
makes the full count unavailable. The measure requires an authorized native
evidence projection.

[^delivery]: Delivery verification and identity.
[^fork]: Historical prefix membership.
[^measure]: Dataset-scoped measure and its expected input grain.
