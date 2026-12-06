//! Developments composing through the world, under the contract-only composition with EDICT in the world slot and
//! OMEN in the narrative slot (NEXUS §11 B4 to B6, §12.3, §14; OMEN §3). A cross-engine reference fixture lives
//! here and never in an engine (D7): the graphs are built in this file over the `example:*` names the reference
//! scenarios hold (`example:shortage`, `example:relief_sent`, `example:review_requested`, `example:witness`,
//! `example:reviewer`).
//!
//! F5: a narrative request that observes tick T is routed at T's B6 and lands at T+1, and the world's answer
//! returns at the B4 after the world commits it.

use edict::{Content, World, WorldConfig};
use nexus::contract::{DecisionCollector, InterventionClass, InterventionDecision, NarrativeRequest};
use nexus::{Composition, ErrorCode, Event, Intent, NarrativeRunner, Observer, Provider, Receipt, Result, Slots, Status, Tick, TickReport, Value};
use omen::logic::{CondExpr, TriBool};
use omen::schema::{ContentPack, GraphDef, NarrativeEffect, NodeDef, NodeKind, OutcomeDef, RoleDef, RoleHold, RoleMode};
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

/// On `example:review_requested`, whoever fills `example:witness` is asked to testify: a world action naming the
/// actor who fills the role (the request carries `actor_id`), given when the world does it, withheld when it does not.
fn testimony() -> GraphDef {
    let mut g = GraphDef::new("example:testimony", 1);
    g.add_role(RoleDef::dynamic("example:witness", "individual"));
    g.completion_condition = CondExpr::NodeOutcomeIs { node_id: "example:testify".into(), outcome_id: "given".into() };
    let mut n = NodeDef::new("example:testify", "arc", NodeKind::WorldAction);
    n.roles = vec!["example:witness".into()];
    n.eligibility = CondExpr::EventOccurred { event_type: "example:review_requested".into() };
    n.start_effects = vec![NarrativeEffect::RequestWorldAction {
        action_type: "core:emit".into(),
        actor_role: Some("example:witness".into()),
        parameters: Value::map([("event_type", s("example:testified"))]),
    }];
    n.outcomes = vec![
        OutcomeDef { id: "given".into(), when: CondExpr::RequestResultIs { expected: "completed".into() }, order: Some(1), effects: vec![] },
        OutcomeDef { id: "withheld".into(), when: CondExpr::RequestResultIs { expected: "failed".into() }, order: Some(2), effects: vec![] },
    ];
    g.add_node(n);
    g
}

/// The reference trial (OMEN `tests/role_holds.rs`): the witness must testify, so the role asks the world to hold
/// whoever fills it against `core:deactivate_individual`; the hearing itself is the host's task.
fn trial() -> GraphDef {
    let mut g = GraphDef::new("example:trial", 1);
    g.completion_condition = CondExpr::NodeOutcomeIs { node_id: "example:hearing".into(), outcome_id: "heard".into() };
    let mut witness = RoleDef::dynamic("example:witness", "individual");
    witness.hold = Some(RoleHold { refuses: vec!["core:deactivate_individual".into()], reason: "must testify".into() });
    g.add_role(witness);
    let mut clerk = RoleDef::dynamic("example:clerk", "individual");
    clerk.distinct_from = vec!["example:witness".into()];
    g.add_role(clerk);
    let mut hearing = NodeDef::new("example:hearing", "arc", NodeKind::HostTask);
    hearing.roles = vec!["example:witness".into(), "example:clerk".into()];
    hearing.start_effects = vec![NarrativeEffect::RequestHostTask { task_type: "example:hold_hearing".into(), parameters: Value::map([]) }];
    hearing.outcomes = vec![OutcomeDef { id: "heard".into(), when: CondExpr::RequestResultIs { expected: "completed".into() }, order: Some(1), effects: vec![] }];
    g.add_node(hearing);
    g
}

/// A review opened by whoever the context names as reviewer (spec 11: a context role resolves the value supplied
/// at instance creation), once the world says that reviewer is there. A second node waits for
/// `example:review_requested` itself.
fn review() -> GraphDef {
    let mut g = GraphDef::new("example:review", 1);
    g.completion_condition = CondExpr::NodeOutcomeIs { node_id: "example:open_review".into(), outcome_id: "opened".into() };
    let mut reviewer = RoleDef::dynamic("example:reviewer", "individual");
    reviewer.mode = RoleMode::Context("reviewer_id".into());
    reviewer.replacement_allowed = false;
    g.add_role(reviewer);
    let mut open = NodeDef::new("example:open_review", "arc", NodeKind::Observe);
    open.roles = vec!["example:reviewer".into()];
    open.eligibility = CondExpr::EntityAvailable { role: "example:reviewer".into() };
    open.outcomes = vec![OutcomeDef {
        id: "opened".into(),
        when: CondExpr::Lit(TriBool::True),
        order: Some(1),
        effects: vec![NarrativeEffect::EstablishAssertion { proposition: "example:case_open".into(), perspective: "institution".into() }],
    }];
    g.add_node(open);
    let mut on_request = NodeDef::new("example:await_request", "arc", NodeKind::Narrative);
    on_request.eligibility = CondExpr::EventOccurred { event_type: "example:review_requested".into() };
    on_request.outcomes = vec![OutcomeDef { id: "seen".into(), when: CondExpr::Lit(TriBool::True), order: Some(1), effects: vec![] }];
    g.add_node(on_request);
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

// ------------------------------------------------------------------------------------------------------ OM-04.T2 (AT-09 across instances)

/// Two instances hold one exclusion key between them (spec 12; AT-09, here across instances): both are eligible
/// on the same shortage; the one first in instance order selects and holds the key while its request is open,
/// and the other is left for later. When the world's answer resolves the first, the key is released and the
/// other selects at that tick's B5. Each asks the world once.
#[test]
fn a_development_deferred_by_an_exclusion_key_another_holds_is_selected_when_it_is_released() {
    const KEY: &str = "example:relief_effort";
    let mut world = edict_world(&["person:1", "person:2"]);
    let mut pack = ContentPack::new("example:developments", "1");
    pack.add_graph(relief("example:local_relief", Some(KEY)));
    let mut dom = domain(&world, "one_key", pack);
    let first = dom.instantiate_graph("example:local_relief", BTreeMap::new(), "start:1").unwrap();
    let second = dom.instantiate_graph("example:local_relief", BTreeMap::new(), "start:2").unwrap();
    assert!(first < second, "instance ids follow the order of creation");
    let mut comp = composition(&world, &dom, None);
    world.submit_command(&cmd("host:shortage", "core:emit", Value::map([("event_type", s("example:shortage"))]))).unwrap();

    // Tick 1: both are eligible; the lower instance id selects (spec 15.2) and holds the key; the other waits.
    let rep = step(&mut comp, &mut world, &mut dom, 1);
    let epoch = rep.narrative_epoch.as_ref().unwrap();
    assert_eq!((int(epoch, "occurrences_selected"), int(epoch, "requests_created")), (1, 1), "{epoch:?}");
    let occ1 = occurrence(&dom, &first, "example:dispatch_relief");
    assert_eq!(occ1.status, OccurrenceStatus::Active);
    assert_eq!(dom.reservations.get(KEY).map(String::as_str), Some(occ1.occurrence_id.as_str()), "the key is held by the occurrence that selected");
    assert!(dom.instances[&second].occurrences.is_empty(), "the second instance is deferred: the key is reserved");
    let (request1, operation1, sent1) = queued(&rep, &world);
    assert_eq!(request1, occ1.request_ids[0]);
    assert_eq!((sent1.action_type.as_str(), sent1.effective_tick), ("core:emit", Some(2)));

    // Tick 2: the world commits the first relief; the key is released at B4; the second selects at B5.
    let before = world.events().len();
    let rep = step(&mut comp, &mut world, &mut dom, 2);
    assert_eq!(committed(&world, before, "example:relief_sent").tick, 2);
    assert_eq!(world.command_status(&operation1).unwrap().status, Status::Completed);
    assert_eq!(occurrence(&dom, &first, "example:dispatch_relief").outcome_id.as_deref(), Some("sent"));
    assert_eq!(dom.instances[&first].status, InstanceStatus::Resolved);
    let occ2 = occurrence(&dom, &second, "example:dispatch_relief");
    assert_eq!((occ2.status, occ2.selected_tick), (OccurrenceStatus::Active, 2), "selected once the key was released");
    assert_eq!(dom.reservations.get(KEY).map(String::as_str), Some(occ2.occurrence_id.as_str()), "the key passes to the second");
    let (request2, operation2, sent2) = queued(&rep, &world);
    assert_eq!(request2, occ2.request_ids[0]);
    assert_eq!((sent2.action_type.as_str(), sent2.effective_tick), ("core:emit", Some(3)));

    // Tick 3: the second's relief commits; nothing was asked twice.
    let before = world.events().len();
    step(&mut comp, &mut world, &mut dom, 3);
    assert_eq!(committed(&world, before, "example:relief_sent").tick, 3);
    assert_eq!(world.command_status(&operation2).unwrap().status, Status::Completed);
    assert_eq!(dom.instances[&second].status, InstanceStatus::Resolved);
    assert!(dom.reservations.is_empty());
    for inst in [&first, &second] {
        assert_eq!(dom.instances[inst].occurrences.len(), 1, "{inst}: one occurrence, one request");
    }
    assert_eq!(world.events().iter().filter(|e| e.event_type == "example:relief_sent").count(), 2, "one relief per instance, neither duplicated");
    world.check_invariants().unwrap();
    dom.check_invariants().unwrap();
}

// ------------------------------------------------------------------------------------------------------ OM-04.T2, NEXUS §14

/// The host's decision code in the agency slot: it answers a narrative request as told and decides nothing else.
struct Decider {
    answer: InterventionDecision,
    asked: Vec<NarrativeRequest>,
}

impl DecisionCollector for Decider {
    fn collect_decisions(&mut self, _tx_id: &str, _tick: Tick, _world: &dyn Provider, _observer: &Observer, _budget: usize) -> Result<Vec<Intent>> {
        Ok(Vec::new())
    }
    fn commit_decisions(&mut self, _tx_id: &str) -> Result<()> {
        Ok(())
    }
    fn abort_decisions(&mut self, _tx_id: &str) -> Result<()> {
        Ok(())
    }
    fn observe_events(&mut self, _events: &[Event]) -> Result<()> {
        Ok(())
    }
    fn apply_outcome(&mut self, _receipt: &Receipt) -> Result<()> {
        Ok(())
    }
    fn narrative_request(&mut self, req: &NarrativeRequest) -> Result<InterventionDecision> {
        self.asked.push(req.clone());
        Ok(self.answer.clone())
    }
}

/// A narrative request naming an actor reaches the world only through that actor's decision authority (NEXUS §14;
/// AUTH-003, AUTH-004; rule 3). OMEN's node names its witness. A collector that refuses is asked, and the occurrence
/// is told `failed`, with nothing submitted to EDICT; one that accepts lets the intent through under the actor's
/// reference, and the world's answer resolves the occurrence.
#[test]
fn a_narrative_request_naming_an_actor_reaches_the_world_only_through_the_actor_s_decision_authority() {
    let mut pack = ContentPack::new("example:developments", "1");
    pack.add_graph(testimony());
    let start = |world: &mut World, dom: &mut OmenDomain| -> String {
        world.submit_command(&cmd("host:review", "core:emit", Value::map([("event_type", s("example:review_requested"))]))).unwrap();
        dom.instantiate_graph("example:testimony", BTreeMap::new(), "start:1").unwrap()
    };

    // Refused.
    let mut world = edict_world(&["person:1", "person:2"]);
    let mut dom = domain(&world, "actor", pack.clone());
    let inst = start(&mut world, &mut dom);
    let mut comp = composition(&world, &dom, Some("host:decider"));
    let mut decider = Decider { answer: InterventionDecision::Refuse { reason: "WITNESS_REFUSES".into() }, asked: Vec::new() };
    let rep = comp.step_tick(&mut world, Some(&mut decider), Some(&mut dom), &Observer::unrestricted("host"), 1, 100).unwrap();
    assert_eq!(decider.asked.len(), 1, "only the request naming an actor is asked");
    let req = &decider.asked[0];
    assert_eq!(
        (req.class, req.actor_id.as_deref(), req.graph_id.as_str(), req.action_type.as_str()),
        (InterventionClass::RequestMotivation, Some("person:1"), "example:testimony", "core:emit"),
        "{req:?}"
    );
    assert_eq!(req.parameters.get("event_type"), Some(&s("example:testified")));
    assert_eq!(rep.routed_requests.len(), 1, "{:?}", rep.routed_requests);
    assert_eq!((text(&rep.routed_requests[0], "request_id"), rep.routed_requests[0].get("outcome")), (req.request_id.as_str(), Some(&s("refused:WITNESS_REFUSES"))));
    // The world was not asked: no receipt, no command, no event.
    let op = format!("{SESSION}:request:{}", req.request_id);
    assert_eq!(world.command_status(&op).unwrap_err().code, ErrorCode::UnknownReference, "nothing was submitted to EDICT");
    assert!(!world.command_log().iter().any(|i| i.action_type == "core:emit" && i.parameters.get("event_type") == Some(&s("example:testified"))));
    assert!(!world.events().iter().any(|e| e.event_type == "example:testified"));
    // The occurrence is told it failed, and why; the development is not over.
    let occ = occurrence(&dom, &inst, "example:testify");
    assert_eq!((occ.status, occ.outcome_id.as_deref()), (OccurrenceStatus::Failed, Some("withheld")));
    let out = &dom.outbox[&req.request_id];
    assert_eq!(out.status, RequestStatus::Failed);
    assert_eq!(out.result_payload.get("code"), Some(&s("WITNESS_REFUSES")));
    assert_eq!(dom.instances[&inst].status, InstanceStatus::Running);
    world.check_invariants().unwrap();
    dom.check_invariants().unwrap();

    // Accepted: the intent reaches EDICT under the actor's reference.
    let mut world = edict_world(&["person:1", "person:2"]);
    let mut dom = domain(&world, "actor", pack.clone());
    let inst = start(&mut world, &mut dom);
    let mut comp = composition(&world, &dom, Some("host:decider"));
    let mut decider = Decider { answer: InterventionDecision::Accept, asked: Vec::new() };
    let rep = comp.step_tick(&mut world, Some(&mut decider), Some(&mut dom), &Observer::unrestricted("host"), 1, 100).unwrap();
    assert_eq!(decider.asked.len(), 1);
    let (request, op, sent) = queued(&rep, &world);
    assert_eq!(request, decider.asked[0].request_id);
    assert_eq!(
        (sent.actor_ref.as_deref(), sent.issuer_id.as_str(), sent.action_type.as_str(), sent.effective_tick),
        (Some("person:1"), format!("{SESSION}:narrative").as_str(), "core:emit", Some(2)),
        "the intent reaches EDICT under the actor's reference"
    );
    assert_eq!(sent.parameters.get("event_type"), Some(&s("example:testified")));
    assert_eq!(world.command_status(&op).unwrap().status, Status::Queued);
    assert!(!world.events().iter().any(|e| e.event_type == "example:testified"), "the world has not committed it yet");
    assert_eq!(occurrence(&dom, &inst, "example:testify").status, OccurrenceStatus::Active, "waiting on the world");

    // Tick 2: the world commits the testimony by that actor; the occurrence resolves on the answer.
    let before = world.events().len();
    step(&mut comp, &mut world, &mut dom, 2);
    let testified = committed(&world, before, "example:testified");
    assert_eq!((testified.tick, testified.actor_id.as_deref()), (2, Some("person:1")));
    assert_eq!(world.command_status(&op).unwrap().status, Status::Completed);
    let occ = occurrence(&dom, &inst, "example:testify");
    assert_eq!((occ.status, occ.outcome_id.as_deref()), (OccurrenceStatus::Resolved, Some("given")));
    assert_eq!(dom.instances[&inst].status, InstanceStatus::Resolved);
    world.check_invariants().unwrap();
    dom.check_invariants().unwrap();
}

// ------------------------------------------------------------------------------------------------------ OM-04.T2 (EDICT half), OMEN §11.2

/// A role's hold is a request the world answers (OMEN §11.2: the narrative only asks; the provider's own
/// reservation protects the entity). OMEN's `core:place_hold` is admitted by EDICT, which then refuses the named
/// operation on the held entity and nothing else; when the graph ends, OMEN's `core:release_hold` releases it
/// and the operation goes through.
#[test]
fn a_hold_om_en_requests_is_admitted_by_edict_and_refuses_the_named_operation() {
    let mut pack = ContentPack::new("example:developments", "1");
    pack.add_graph(trial());
    let mut world = edict_world(&["person:1", "person:2", "person:3"]);
    let mut dom = domain(&world, "hold", pack);
    let inst = dom.instantiate_graph("example:trial", BTreeMap::new(), "start:1").unwrap();
    let mut comp = composition(&world, &dom, None);
    let hold_id = format!("hold:{inst}:example:witness:person:1");
    let holder = format!("omen:{inst}");
    let refuses = nexus::json::parse(r#"["core:deactivate_individual"]"#).unwrap();
    let exile = || cmd("host:exile", "core:deactivate_individual", Value::map([("individual", s("person:1"))]));

    // Tick 1: B5 binds the witness and asks the world to hold them (and the host for the hearing); B6 routes the hold.
    let rep = step(&mut comp, &mut world, &mut dom, 1);
    assert_eq!(dom.instances[&inst].bindings["example:witness"].entities, vec!["person:1".to_string()], "the first in id order");
    assert!(dom.holds.contains_key(&hold_id));
    let (hold, op_hold, sent) = queued(&rep, &world);
    assert_eq!((sent.action_type.as_str(), sent.effective_tick, sent.actor_ref.as_deref()), ("core:place_hold", Some(2), None));
    assert_eq!(
        (text(&sent.parameters, "id"), text(&sent.parameters, "entity"), text(&sent.parameters, "holder"), text(&sent.parameters, "reason")),
        (hold_id.as_str(), "person:1", holder.as_str(), "must testify")
    );
    assert_eq!(sent.parameters.get("refuses"), Some(&refuses));
    assert_eq!(dom.outbox[&hold].status, RequestStatus::Pending, "the world has not answered yet");
    assert_eq!(rep.routed_requests.len(), 1, "the hold is the one world request of the tick: {:?}", rep.routed_requests);
    let hearing = dom.read_pending_requests(Some("host")).into_iter().find(|r| r.action_type == "example:hold_hearing").map(|r| r.request_id).expect("the hearing is the host's to answer");

    // Tick 2: EDICT admits the hold and tells the narrative at B4.
    let before = world.events().len();
    let rep = step(&mut comp, &mut world, &mut dom, 2);
    assert_eq!(committed(&world, before, "hold.placed").tick, 2);
    assert_eq!(world.command_status(&op_hold).unwrap().status, Status::Completed);
    assert_eq!(dom.outbox[&hold].status, RequestStatus::Completed);
    let record = world.state().rec("holds", &hold_id).expect("EDICT holds the record").clone();
    assert_eq!((record.get("status"), record.get("holder"), record.get("entity"), record.get("refuses")), (Some(&s("active")), Some(&s(holder.as_str())), Some(&s("person:1")), Some(&refuses)));
    assert_eq!((dom.instances[&inst].status, dom.outbox[&hearing].status), (InstanceStatus::Running, RequestStatus::Pending), "the hold resolves nothing: the hearing still waits for the host");
    // The named operation on the held person is refused, with the hold's reason, and changes nothing.
    let check = Provider::validate(&world, &exile()).unwrap();
    assert!(!check.ok && check.code == Some(ErrorCode::PreconditionFailed), "{check:?}");
    assert!(check.message.contains("person:1 is held by omen:") && check.message.contains("core:deactivate_individual is refused"), "{}", check.message);
    let events_before = world.events().len();
    assert_eq!(world.submit_command(&exile()).unwrap().status, Status::Queued, "queued; the world answers when the command would run");
    assert_eq!(world.events().len(), events_before, "nothing is committed by a submission");
    assert_eq!(world.state().rec("individuals", "person:1").unwrap().get("status"), Some(&s("active")));
    // An operation the hold does not name is admitted on the same person.
    let account = cmd("host:account", "core:create_account", Value::map([("id", s("acct:1")), ("owner", s("person:1"))]));
    assert!(Provider::validate(&world, &account).unwrap().ok, "the hold refuses only what it names");
    assert_eq!(world.submit_command(&account).unwrap().status, Status::Queued);
    assert_eq!(rep.routed_requests.len(), 1, "the hold's own result is the tick's one entry: {:?}", rep.routed_requests);

    // The host holds the hearing; the graph ends and asks the world to release the hold.
    let r = NarrativeRunner::submit_narrative_input(&mut dom, "host:hearing:1", "core:record_task_result", Value::map([("request_id", s(&hearing)), ("status", s("completed"))])).unwrap();
    assert_eq!(r.status, Status::Completed);

    // Tick 3: the refused operation fails in the world's tick with the hold's reason and commits nothing; the one
    // the hold does not name goes through; B5 ends the graph and B6 routes the release.
    let rep = step(&mut comp, &mut world, &mut dom, 3);
    let r = world.command_status("host:exile").unwrap();
    assert_eq!((r.status, r.code), (Status::Failed, Some(ErrorCode::PreconditionFailed)), "{r:?}");
    assert!(r.message.contains("person:1 is held by omen:") && r.message.contains("core:deactivate_individual is refused"), "{}", r.message);
    assert_eq!(world.events().iter().filter(|e| e.event_type == "individual.deactivated").count(), 0, "the person was not deactivated");
    assert_eq!(world.state().rec("individuals", "person:1").unwrap().get("status"), Some(&s("active")));
    assert_eq!(world.command_status("host:account").unwrap().status, Status::Completed);
    assert!(world.state().accounts.contains_key("acct:1"));
    assert_eq!(dom.instances[&inst].status, InstanceStatus::Resolved);
    assert!(dom.holds.is_empty());
    let (release, op_release, sent) = queued(&rep, &world);
    assert_eq!((sent.action_type.as_str(), sent.effective_tick), ("core:release_hold", Some(4)));
    assert_eq!((text(&sent.parameters, "hold"), text(&sent.parameters, "holder")), (hold_id.as_str(), holder.as_str()));

    // Tick 4: EDICT releases the hold and tells the narrative; the named operation is admitted again.
    let before = world.events().len();
    step(&mut comp, &mut world, &mut dom, 4);
    assert_eq!(committed(&world, before, "hold.released").tick, 4);
    assert_eq!(world.command_status(&op_release).unwrap().status, Status::Completed);
    assert_eq!(world.state().rec("holds", &hold_id).unwrap().get("status"), Some(&s("released")));
    assert_eq!(dom.outbox[&release].status, RequestStatus::Completed);
    let again = cmd("host:exile:2", "core:deactivate_individual", Value::map([("individual", s("person:1"))]));
    assert!(Provider::validate(&world, &again).unwrap().ok, "released: the operation is no longer refused");
    assert_eq!(world.submit_command(&again).unwrap().status, Status::Queued);

    // Tick 5: it goes through.
    step(&mut comp, &mut world, &mut dom, 5);
    assert_eq!(world.command_status("host:exile:2").unwrap().status, Status::Completed);
    assert_eq!(world.state().rec("individuals", "person:1").unwrap().get("status"), Some(&s("inactive")));
    assert_eq!(world.events().iter().filter(|e| e.event_type == "hold.placed").count(), 1, "the hold was asked for once");
    assert_eq!(world.state().rec("holds", &hold_id).unwrap().get("status"), Some(&s("released")), "and stays released");
    world.check_invariants().unwrap();
    dom.check_invariants().unwrap();
}

// ------------------------------------------------------------------------------------------------------ OM-01.T1 (by the host's input; D5)

/// A host starts a graph with its context when the world changes (OMEN §22.1: instantiation is an input; §7.2: the
/// instance carries its context; D5: which template applies is the host's answer, not OMEN's choice). After a
/// tick whose B4 delivers `example:review_requested`, the host starts `example:review` naming the reviewer; at the
/// next tick's B5 the context role is bound to that entity, as the world answers for it, and the first node is
/// selected.
///
/// An instance is evaluated against its initial frontier (OMEN §9.3: "Triggers request evaluation; they do not
/// establish truth. ... Evaluate a new instance against its initial frontier."): `process_epoch` reads the world's
/// events after the narrative's cursor and fills the instances that exist, so an instance is not given the events
/// committed before it existed. The graph a host starts on seeing an event is therefore judged against the world as
/// the change left it, not against the event itself; the second node of the fixture, which waits for the event,
/// shows that.
#[test]
fn a_host_starts_a_graph_with_its_context_when_the_world_changes() {
    let mut pack = ContentPack::new("example:developments", "1");
    pack.add_graph(review());
    let mut world = edict_world(&["person:1", "person:2"]);
    let mut dom = domain(&world, "context", pack);
    let mut comp = composition(&world, &dom, None);
    world.submit_command(&cmd("host:review", "core:emit", Value::map([("event_type", s("example:review_requested"))]))).unwrap();

    // Tick 1: B4 delivers the request; with no instance there is nothing to evaluate.
    let rep = step(&mut comp, &mut world, &mut dom, 1);
    let requested = rep.world_events.iter().find(|e| e.event_type == "example:review_requested").expect("B4 delivers the event committed at tick 1");
    assert_eq!(requested.tick, 1);
    assert!(dom.instances.is_empty());
    assert_eq!(int(rep.narrative_epoch.as_ref().unwrap(), "occurrences_selected"), 0);
    assert!(rep.routed_requests.is_empty());

    // The host, on seeing the change, starts the applicable graph with its context: who reviews.
    let context = BTreeMap::from([("reviewer_id".to_string(), s("person:2"))]);
    let r = NarrativeRunner::submit_narrative_input(&mut dom, "host:start:1", "core:instantiate_graph", Value::map([("graph_id", s("example:review")), ("context", Value::Map(context.clone()))])).unwrap();
    assert_eq!(r.status, Status::Completed);
    let inst = r.message.clone();
    assert!(dom.instances.contains_key(&inst));
    assert_eq!((dom.instances[&inst].graph_id.as_str(), dom.instances[&inst].context.clone()), ("example:review", context));

    // Tick 2: B5 binds the context role to the entity the context named, as the world says it is there, and
    // selects the first node; an observation asks nothing of the world.
    let rep = step(&mut comp, &mut world, &mut dom, 2);
    let epoch = rep.narrative_epoch.as_ref().unwrap();
    assert_eq!(int(epoch, "occurrences_selected"), 1, "{epoch:?}");
    assert_eq!(dom.instances[&inst].bindings["example:reviewer"].entities, vec!["person:2".to_string()], "the context role is bound to the context's entity");
    let occ = occurrence(&dom, &inst, "example:open_review");
    assert_eq!((occ.status, occ.selected_tick, occ.outcome_id.as_deref()), (OccurrenceStatus::Resolved, 2, Some("opened")));
    assert_eq!(dom.instances[&inst].status, InstanceStatus::Resolved);
    assert!(dom.instances[&inst].assertions.values().any(|x| x.proposition == "example:case_open" && x.active));
    assert!(rep.routed_requests.is_empty(), "{:?}", rep.routed_requests);
    // The event that moved the host was committed before the instance existed: it does not reach the instance.
    let trace = dom.explain_selection(&occ.occurrence_id).unwrap();
    assert!(trace.deferred_reasons.contains(&("example:await_request".to_string(), "ELIGIBILITY_FALSE".to_string())), "{:?}", trace.deferred_reasons);

    // The context says who; the world says whether they are there. A context naming someone the world does not
    // hold binds nothing and selects nothing, and the epoch says why.
    let nobody_context = BTreeMap::from([("reviewer_id".to_string(), s("person:nobody"))]);
    let r = NarrativeRunner::submit_narrative_input(&mut dom, "host:start:2", "core:instantiate_graph", Value::map([("graph_id", s("example:review")), ("context", Value::Map(nobody_context))])).unwrap();
    let nobody = r.message.clone();
    let rep = step(&mut comp, &mut world, &mut dom, 3);
    let epoch = rep.narrative_epoch.as_ref().unwrap();
    assert_eq!(int(epoch, "occurrences_selected"), 0, "{epoch:?}");
    assert!(dom.instances[&nobody].bindings.is_empty() && dom.instances[&nobody].occurrences.is_empty());
    let reasons: Vec<String> = epoch
        .get("deferred")
        .and_then(Value::as_list)
        .unwrap()
        .iter()
        .filter(|d| d.get("instance_id").and_then(Value::as_str) == Some(nobody.as_str()) && d.get("node_id").and_then(Value::as_str) == Some("example:open_review"))
        .map(|d| d.get("reason").and_then(Value::as_str).unwrap_or("").to_string())
        .collect();
    assert_eq!(reasons, vec!["BINDING_UNAVAILABLE: context role example:reviewer entity person:nobody unavailable".to_string()], "the world's answer, not the context's, binds the role");
    world.check_invariants().unwrap();
    dom.check_invariants().unwrap();
}
