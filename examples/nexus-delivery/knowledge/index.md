---
okf_version: "0.3"
title: Nexus delivery history
description: Definitions for accepted deliveries and their lineage across simulation histories.
---

# Simulation concepts

- [Delivery](simulation/delivery.md) - A qualifying observed delivery backed by its native receipt.
- [Fork](simulation/fork.md) - A child simulation that inherits a selected verified prefix.
- [Rerun](simulation/rerun.md) - A fresh execution and native history using admitted inputs.

# Measures

- [New deliveries](metrics/new-deliveries.md) - Distinct accepted deliveries originating in the selected run.
- [Total deliveries](metrics/total-deliveries.md) - Distinct accepted deliveries present in the selected history.

# Computations

- [New deliveries computation](computations/new-deliveries.md) - Compute the new_deliveries measure over one verified native history.
- [Total deliveries computation](computations/total-deliveries.md) - Compute the total_deliveries measure over one verified native history.

# Formal model

- [Ontology](ontology.yaml) - Entity types and the origin and history membership relationships.
- [Semantic model](semantic-model.yaml) - The logical relation and scoped measures.
- [Mapping](mapping.yaml) - The correspondence between the formal model and the logical relation.
- [README](README.md) - Source identities, format revisions and conceptual example counts.
