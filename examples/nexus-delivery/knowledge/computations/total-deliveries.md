---
type: Attested Computation
title: Total deliveries computation
description: Compute the total_deliveries measure over one verified native history.
tags: [simulation, delivery, metric]
status: draft
runtime: veoveo-sim-delivery-v2
parameters:
  - {name: report, type: string, required: true}
  - {name: point, type: string, required: false}
computation: /semantic-model.yaml
executor:
  resource: /references/execute-delivery.md
  receipt: [resolved, operation, report, requestedPoint, point, engineRevision, eventOrigins, value]
attester:
  resource: /references/attesters/delivery.mjs
x-veoveo:
  dataset: DELIVERY_HISTORY
  measure: total_deliveries
  unit: deliveries
  mapping: /mapping.yaml
---

# Meaning

Use the authorized native event history for the selected report and point.
The [semantic model](../semantic-model.yaml) defines the measure, and the
[mapping](../mapping.yaml) defines its inputs. Follow the
[execution and verification instructions](../references/execute-delivery.md).
