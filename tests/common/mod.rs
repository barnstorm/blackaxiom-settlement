//! Fixtures shared by more than one test file of this composition: one definition for one named thing (AGENTS.md
//! rule 2). Each test file that uses them declares `mod common;`; a file uses what it needs.
#![allow(dead_code)]

use nexus::Value;
use omen::logic::CondExpr;
use omen::schema::{GraphDef, NarrativeEffect, NodeDef, NodeKind, OutcomeDef};

/// The relief development: on `example:shortage`, ask the world to emit `example:relief_sent`; the development is
/// over once the world has done it, and not done when the world says it failed. `key`, if given, is an exclusion
/// key the occurrence holds while its request is open (OMEN AT-09). Used by `cross_engine.rs` (AT-43, the request
/// carried by hand) and `developments.rs` (the request routed by the composition).
pub fn relief(graph_id: &str, key: Option<&str>) -> GraphDef {
    let mut g = GraphDef::new(graph_id, 1);
    g.completion_condition = CondExpr::NodeOutcomeIs { node_id: "example:dispatch_relief".into(), outcome_id: "sent".into() };
    let mut n = NodeDef::new("example:dispatch_relief", "arc", NodeKind::WorldAction);
    n.eligibility = CondExpr::EventOccurred { event_type: "example:shortage".into() };
    n.exclusion_keys = key.into_iter().map(str::to_string).collect();
    n.start_effects = vec![NarrativeEffect::RequestWorldAction { action_type: "core:emit".into(), actor_role: None, parameters: Value::map([("event_type", "example:relief_sent".into())]) }];
    n.outcomes = vec![
        OutcomeDef { id: "sent".into(), when: CondExpr::RequestResultIs { expected: "completed".into() }, order: Some(1), effects: vec![] },
        OutcomeDef { id: "not_sent".into(), when: CondExpr::RequestResultIs { expected: "failed".into() }, order: Some(2), effects: vec![] },
    ];
    g.add_node(n);
    g
}
