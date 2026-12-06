//! Developments composing through the world, under the contract-only composition with EDICT in the world slot and
//! OMEN in the narrative slot (NEXUS §11 B4 to B6, §12.3, §14; OMEN §3). A cross-engine reference fixture lives
//! here and never in an engine (D7): the graphs are built in this file over the `example:*` names the reference
//! scenarios hold (`example:shortage`, `example:relief_sent`, `example:review_requested`, `example:witness`,
//! `example:reviewer`).
//!
//! F5: a narrative request that observes tick T is routed at T's B6 and lands at T+1, and the world's answer
//! returns at the B4 after the world commits it.

use edict::{Content, World, WorldConfig};
use nexus::{Composition, Event, Intent, Observer, Provider, Slots, Status, TickReport, Value};
use omen::logic::{CondExpr, TriBool};
use omen::schema::{ContentPack, GraphDef, NarrativeEffect, NodeDef, NodeKind, OutcomeDef};
use omen::{DomainConfig, InstanceStatus, Occurrence, OccurrenceStatus, OmenDomain, RequestStatus};
use std::collections::BTreeMap;

const SESSION: &str = "settlement:developments";

fn s(x: &str) -> Value {
    x.into()
}

/// A host command: no actor, no effective tick (the world takes it at its next tick).
fn cmd(id: &str, ty: &str, p: Value) -> Intent {
    Intent {
        operation_id: id.into(),
        issuer_id: "host".into(),
        actor_ref: None,
        action_type: ty.into(),
        schema_version: 1,
        effective_tick: None,
        expected_revisions: Default::default(),
        execution_epoch: None,
        parameters: p,
    }
}

/// An EDICT world at tick 0 with the people a fixture names. Nothing is committed until the first tick.
fn edict_world(people: &[&str]) -> World {
    let mut world = World::create(WorldConfig::new("developments", 1), Content::new()).unwrap();
    for id in people {
        let r = world.submit_command(&cmd(&format!("setup:{id}"), "core:create_individual", Value::map([("id", s(id)), ("display_name", s(id))]))).unwrap();
        assert_eq!(r.status, Status::Queued, "{r:?}");
    }
    world
}

/// OMEN over that world, told the capabilities EDICT advertises and no others: nothing else stands behind them here.
fn domain(world: &World, id: &str, pack: ContentPack) -> OmenDomain {
    let described = Provider::describe(world);
    OmenDomain::create_domain(DomainConfig::new(id, &described.instance_id, 1), pack, &described.capabilities).unwrap()
}

/// The composition over the two: EDICT fills the world slot, OMEN the narrative slot; the agency slot is filled by
/// the host's own code only where a test says so (rule 1).
fn composition(world: &World, dom: &OmenDomain, agency: Option<&str>) -> Composition {
    let slots = Slots {
        clock: "host:clock".into(),
        world: Some(Provider::describe(world).instance_id),
        agency: agency.map(str::to_string),
        narrative: Some(Provider::describe(dom).instance_id),
        ..Slots::default()
    };
    Composition::new(SESSION, &slots, &[world]).unwrap()
}

fn step(comp: &mut Composition, world: &mut World, dom: &mut OmenDomain, tick: i64) -> TickReport {
    comp.step_tick(world, None, Some(dom), &Observer::unrestricted("host"), tick, 100).unwrap()
}

fn occurrence<'a>(dom: &'a OmenDomain, inst: &str, node: &str) -> &'a Occurrence {
    dom.instances[inst].occurrences.values().find(|o| o.node_id == node).unwrap_or_else(|| panic!("no occurrence of {node} in {inst}"))
}

fn int(v: &Value, key: &str) -> i64 {
    v.get(key).and_then(Value::as_int).unwrap_or_else(|| panic!("{key} missing: {v:?}"))
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or_else(|| panic!("{key} missing: {v:?}"))
}

/// The first event of `event_type` the world committed after its `after`th event.
fn committed<'a>(world: &'a World, after: usize, event_type: &str) -> &'a Event {
    world.events()[after..].iter().find(|e| e.event_type == event_type).unwrap_or_else(|| panic!("no {event_type} after event {after}"))
}

/// The one request the composition routed to the world this tick that the world queued: its request id, the
/// operation id the world knows it by, and the intent the world took.
fn queued(rep: &TickReport, world: &World) -> (String, String, Intent) {
    let entries: Vec<&Value> = rep.routed_requests.iter().filter(|r| r.get("outcome") == Some(&s("queued"))).collect();
    assert_eq!(entries.len(), 1, "{:?}", rep.routed_requests);
    let op = text(entries[0], "operation_id").to_string();
    let intent = world.command_log().iter().find(|i| i.operation_id == op).cloned().unwrap_or_else(|| panic!("{op} did not reach the world"));
    (text(entries[0], "request_id").to_string(), op, intent)
}

// -------------------------------------------------------------------------------------------------------------- fixtures

/// On `example:shortage`, ask the world to emit `example:relief_sent` (`cross_engine.rs` carries this request by
/// hand); the development is over once the world has done it, and not done when the world says it failed. `key`,
/// if given, is an exclusion key the occurrence holds while its request is open (AT-09).
fn relief(graph_id: &str, key: Option<&str>) -> GraphDef {
    let mut g = GraphDef::new(graph_id, 1);
    g.completion_condition = CondExpr::NodeOutcomeIs { node_id: "example:dispatch_relief".into(), outcome_id: "sent".into() };
    let mut n = NodeDef::new("example:dispatch_relief", "arc", NodeKind::WorldAction);
    n.eligibility = CondExpr::EventOccurred { event_type: "example:shortage".into() };
    n.exclusion_keys = key.into_iter().map(str::to_string).collect();
    n.start_effects = vec![NarrativeEffect::RequestWorldAction { action_type: "core:emit".into(), actor_role: None, parameters: Value::map([("event_type", s("example:relief_sent"))]) }];
    n.outcomes = vec![
        OutcomeDef { id: "sent".into(), when: CondExpr::RequestResultIs { expected: "completed".into() }, order: Some(1), effects: vec![] },
        OutcomeDef { id: "not_sent".into(), when: CondExpr::RequestResultIs { expected: "failed".into() }, order: Some(2), effects: vec![] },
    ];
    g.add_node(n);
    g
}

/// On `example:relief_sent`: the relief is noticed, and the development is over.
fn relief_noticed() -> GraphDef {
    let mut g = GraphDef::new("example:relief_noticed", 1);
    g.completion_condition = CondExpr::NodeOutcomeIs { node_id: "example:note_relief".into(), outcome_id: "noted".into() };
    let mut n = NodeDef::new("example:note_relief", "arc", NodeKind::Observe);
    n.eligibility = CondExpr::EventOccurred { event_type: "example:relief_sent".into() };
    n.outcomes = vec![OutcomeDef {
        id: "noted".into(),
        when: CondExpr::Lit(TriBool::True),
        order: Some(1),
        effects: vec![NarrativeEffect::EstablishAssertion { proposition: "example:relief_under_way".into(), perspective: "settlement".into() }],
    }];
    g.add_node(n);
    g
}

// ------------------------------------------------------------------------------------------------------ OM-04.T1, SYS-05

/// One development's committed outcome opens another through the world and nowhere else (OMEN §3; NEXUS §12.3;
/// SYS-05): graph A asks the world for `example:relief_sent` on seeing `example:shortage`; graph B opens on
/// `example:relief_sent`. A selects at tick 1's B5, its request is routed at B6 for tick 2 (F5), EDICT commits
/// the relief at tick 2, and B selects at tick 2's B5 and not at tick 1's.
#[test]
fn one_development_s_committed_outcome_opens_another_through_the_world() {
    let mut world = edict_world(&["person:1", "person:2"]);
    let mut pack = ContentPack::new("example:developments", "1");
    pack.add_graph(relief("example:relief", None));
    pack.add_graph(relief_noticed());
    let mut dom = domain(&world, "chain", pack);
    let a = dom.instantiate_graph("example:relief", BTreeMap::new(), "start:a").unwrap();
    let b = dom.instantiate_graph("example:relief_noticed", BTreeMap::new(), "start:b").unwrap();
    let mut comp = composition(&world, &dom, None);

    // The host reports the shortage; the world commits it with tick 1.
    world.submit_command(&cmd("host:shortage", "core:emit", Value::map([("event_type", s("example:shortage"))]))).unwrap();

    // Tick 1: B4 delivers the shortage; B5 selects A and not B; B6 routes A's request to the world for tick 2.
    let before = world.events().len();
    let rep = step(&mut comp, &mut world, &mut dom, 1);
    assert_eq!(committed(&world, before, "example:shortage").tick, 1, "committed at tick 1");
    assert!(rep.world_events.iter().any(|e| e.event_type == "example:shortage"), "B4 delivers it: {:?}", rep.world_events.iter().map(|e| e.event_type.as_str()).collect::<Vec<_>>());
    let epoch = rep.narrative_epoch.as_ref().expect("B5 ran an epoch");
    assert_eq!((int(epoch, "tick"), int(epoch, "occurrences_selected"), int(epoch, "requests_created")), (1, 1, 1), "{epoch:?}");
    let occ_a = occurrence(&dom, &a, "example:dispatch_relief");
    assert_eq!((occ_a.status, occ_a.selected_tick), (OccurrenceStatus::Active, 1), "A selects at tick 1's B5");
    assert!(dom.instances[&b].occurrences.is_empty(), "B does not select at tick 1: the world has not committed example:relief_sent");
    assert!(dom.instances[&b].seen_event_types.contains("example:shortage") && !dom.instances[&b].seen_event_types.contains("example:relief_sent"));
    let (request_a, operation_a, sent) = queued(&rep, &world);
    assert_eq!(request_a, occ_a.request_ids[0]);
    assert_eq!(operation_a, format!("{SESSION}:request:{request_a}"));
    assert_eq!(
        (sent.action_type.as_str(), sent.effective_tick, sent.actor_ref.as_deref(), sent.issuer_id.as_str()),
        ("core:emit", Some(2), None, format!("{SESSION}:narrative").as_str()),
        "routed at B6 for tick 2, naming no actor, from the narrative"
    );
    assert_eq!(sent.parameters.get("event_type"), Some(&s("example:relief_sent")));
    assert_eq!(world.command_status(&operation_a).unwrap().status, Status::Queued);
    assert!(!world.events().iter().any(|e| e.event_type == "example:relief_sent"), "nothing is committed before the world's tick");

    // Tick 2: the world commits the relief at tick 2; B4 tells A; B5 selects B.
    let before = world.events().len();
    let rep = step(&mut comp, &mut world, &mut dom, 2);
    assert_eq!(committed(&world, before, "example:relief_sent").tick, 2, "EDICT commits A's outcome at tick 2");
    assert_eq!(world.command_status(&operation_a).unwrap().status, Status::Completed);
    let occ_a = occurrence(&dom, &a, "example:dispatch_relief");
    assert_eq!((occ_a.status, occ_a.outcome_id.as_deref()), (OccurrenceStatus::Resolved, Some("sent")), "the world's answer reached A at B4");
    assert_eq!(dom.outbox[&request_a].status, RequestStatus::Completed);
    assert_eq!(dom.instances[&a].status, InstanceStatus::Resolved);
    assert_eq!(rep.routed_requests.len(), 1, "only the result of A's request: {:?}", rep.routed_requests);
    assert_eq!((text(&rep.routed_requests[0], "request_id"), rep.routed_requests[0].get("status")), (request_a.as_str(), Some(&s("completed"))));
    let epoch = rep.narrative_epoch.as_ref().unwrap();
    assert_eq!(int(epoch, "occurrences_selected"), 1, "{epoch:?}");
    let occ_b = occurrence(&dom, &b, "example:note_relief");
    assert_eq!((occ_b.status, occ_b.selected_tick, occ_b.outcome_id.as_deref()), (OccurrenceStatus::Resolved, 2, Some("noted")), "B selects at tick 2's B5, on the relief the world committed");
    assert_eq!(dom.instances[&b].status, InstanceStatus::Resolved);
    assert!(dom.instances[&b].assertions.values().any(|x| x.proposition == "example:relief_under_way" && x.active));
    world.check_invariants().unwrap();
    dom.check_invariants().unwrap();
}
