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

mod common;
use common::relief;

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
    fn observe_events(&mut self, _events: &[nexus::Shared<Event>]) -> Result<()> {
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
    assert_eq!(dom.outbox[&hold].status, RequestStatus::Dispatched, "sent (OMEN 16.2), and the world has not answered yet");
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

// ------------------------------------------------------------------------------------------------------ OM-01.T1 (by the host's input: a template that declares no trigger)

/// A host starts a graph with its context when the world changes (OMEN §22.1: instantiation is an input; §7.2: the
/// instance carries its context). A graph is started one of two ways. A template that declares `activation_triggers`
/// is started by OMEN itself when a trigger fires: which template applies is declared content that OMEN evaluates
/// (OMEN addendum 01 §1, the reading of D9 for OM-01; `declared_triggers_start_two_suits_…` below). A template that
/// declares none is started only by a host's `core:instantiate_graph`, so a host that wants to decide which template
/// applies declares no triggers (rule 1: every part optional). `example:review` declares none: after a tick whose B4
/// delivers `example:review_requested`, OMEN starts nothing and considers no firing; the host starts `example:review`
/// naming the reviewer; at the next tick's B5 the context role is bound to that entity, as the world answers for it,
/// and the first node is selected.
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

    // Tick 1: B4 delivers the request. The template declares no trigger, so OMEN starts nothing and has no activation
    // decision to explain; with no instance there is nothing to evaluate.
    assert!(review().activation_triggers.is_empty(), "the host-started case is a template with no declared trigger");
    let rep = step(&mut comp, &mut world, &mut dom, 1);
    let requested = rep.world_events.iter().find(|e| e.event_type == "example:review_requested").expect("B4 delivers the event committed at tick 1");
    assert_eq!(requested.tick, 1);
    assert!(dom.instances.is_empty(), "OMEN starts no template that declares no trigger");
    assert!(dom.activation_trace().is_empty() && dom.explain_activation("example:review").is_empty(), "{:?}", dom.activation_trace());
    assert_eq!(int(rep.narrative_epoch.as_ref().unwrap(), "occurrences_selected"), 0);
    assert!(rep.routed_requests.is_empty());

    // The host, on seeing the change, starts the applicable graph with its context: who reviews.
    let context = BTreeMap::from([("reviewer_id".into(), s("person:2"))]);
    let r = NarrativeRunner::submit_narrative_input(&mut dom, "host:start:1", "core:instantiate_graph", Value::map([("graph_id", s("example:review")), ("context", Value::Map(context.clone().into()))])).unwrap();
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
    let nobody_context = BTreeMap::from([("reviewer_id".into(), s("person:nobody"))]);
    let r = NarrativeRunner::submit_narrative_input(&mut dom, "host:start:2", "core:instantiate_graph", Value::map([("graph_id", s("example:review")), ("context", Value::Map(nobody_context.into()))])).unwrap();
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

// ------------------------------------------------------------------------------------------------------ OM-01.T1, OM-04.T2 (declared triggers, two suits, the world's validation)

const FILE: &str = "example:file";
const HEARING: &str = "example:hearing";
const COURT: &str = "example:court";
const BE_HEARD: &str = "example:be_heard";

/// A suit, started by the world's `trigger_event` about the claimant (a declared trigger: OMEN starts it, no
/// template-specific controller; the claimant role is the event's subject, by context). Filing opens an obligation
/// to be heard, which presses `press_after` ticks later. A hearing needs the court open and the obligation open,
/// holds the court (one exclusion key for both suits) and asks the world to use one of the court's sittings for
/// the award; the award is upheld only if the world commits it, and refused if the world refuses it.
fn suit(id: &str, trigger_event: &str, priority: i64, press_after: i64, deadline_ticks: i64) -> GraphDef {
    use omen::schema::{EscalationStep, GraphTrigger, ObligationDef};
    use omen::ObligationStatus;
    let mut g = GraphDef::new(id, 1);
    let mut claimant = RoleDef::dynamic("example:claimant", "individual");
    claimant.mode = RoleMode::Context("subject".into());
    claimant.replacement_allowed = false;
    g.add_role(claimant);
    g.activation_triggers.push(GraphTrigger {
        id: format!("{id}:on_claim"),
        event_type: Some(trigger_event.into()),
        condition: None,
        context_map: BTreeMap::from([("subject".to_string(), "$subject".to_string())]),
        // One suit per claimant: the repeat policy over the dedup key.
        max_instances: Some(1),
        cooldown_ticks: 0,
        dedup_key: vec!["subject".into()],
        priority: 0,
    });
    let mut file = NodeDef::new(FILE, "arc", NodeKind::Narrative);
    file.roles = vec!["example:claimant".into()];
    file.outcomes = vec![OutcomeDef { id: "ok".into(), when: CondExpr::Lit(TriBool::True), order: Some(1), effects: vec![] }];
    g.add_node(file);
    let mut hearing = NodeDef::new(HEARING, "arc", NodeKind::WorldAction);
    hearing.roles = vec!["example:claimant".into()];
    hearing.eligibility = CondExpr::All(vec![
        CondExpr::ObligationIs { obligation_def_id: BE_HEARD.into(), status: ObligationStatus::Open },
        CondExpr::EventOccurred { event_type: "example:court_opens".into() },
    ]);
    hearing.priority = priority;
    hearing.exclusion_keys = vec![COURT.into()];
    // The award uses one of the court's sittings: the world's own operation, which the world validates.
    hearing.start_effects = vec![NarrativeEffect::RequestWorldAction {
        action_type: "core:consume".into(),
        actor_role: None,
        parameters: Value::map([("account", s("acct:court")), ("resource", s("example:sitting")), ("quantity", 1.into())]),
    }];
    hearing.outcomes = vec![
        OutcomeDef {
            id: "upheld".into(),
            when: CondExpr::RequestResultIs { expected: "completed".into() },
            order: Some(1),
            effects: vec![
                NarrativeEffect::EstablishAssertion { proposition: "example:awarded".into(), perspective: "narrator".into() },
                NarrativeEffect::DisposeObligation { obligation_def_id: BE_HEARD.into(), disposition: "heard".into(), terminal_status: ObligationStatus::Fulfilled },
            ],
        },
        OutcomeDef { id: "refused".into(), when: CondExpr::RequestResultIs { expected: "failed".into() }, order: Some(2), effects: vec![] },
    ];
    g.add_node(hearing);
    g.add_obligation(ObligationDef {
        id: BE_HEARD.into(),
        open_on: FILE.into(),
        permitted_dispositions: vec!["heard".into()],
        deadline_ticks,
        escalation: vec![EscalationStep { id: "press".into(), after_ticks: press_after, urgency_delta: 25, target_node: Some(HEARING.into()), activate_gate: None }],
        closure_required: true,
    });
    g.completion_condition = CondExpr::NodeOutcomeIs { node_id: HEARING.into(), outcome_id: "upheld".into() };
    g
}

/// The court as the world holds it: one sitting in its account (the world's own validation: no sitting, no award).
fn court_world() -> World {
    let mut content = Content::new();
    let mut sitting = edict::ResourceDef::new("example:sitting").unwrap();
    sitting.conserved = true;
    content.add_resource_def(sitting).unwrap();
    let mut world = World::create(WorldConfig::new("developments", 1), content).unwrap();
    for (i, c) in [
        cmd("setup:p", "core:create_individual", Value::map([("id", s("person:p")), ("display_name", s("P"))])),
        cmd("setup:g", "core:create_individual", Value::map([("id", s("person:g")), ("display_name", s("G"))])),
        cmd("setup:court", "core:create_entity", Value::map([("id", s("court:1")), ("type", s("example:court"))])),
        cmd("setup:acct", "core:create_account", Value::map([("id", s("acct:court")), ("owner", s("court:1"))])),
        cmd("setup:sitting", "core:produce", Value::map([("account", s("acct:court")), ("resource", s("example:sitting")), ("quantity", 1.into())])),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(world.submit_command(&c).unwrap().status, Status::Queued, "setup {i}");
    }
    world
}

fn emit_about(id: &str, event_type: &str, subject: Option<&str>) -> Intent {
    let subjects = Value::List(subject.into_iter().map(s).collect());
    cmd(id, "core:emit", Value::map([("event_type", s(event_type)), ("subjects", subjects)]))
}

fn deferred_reason(rep: &TickReport, inst: &str, node: &str) -> Option<String> {
    rep.narrative_epoch.as_ref()?.get("deferred")?.as_list()?.iter().find(|d| d.get("instance_id").and_then(Value::as_str) == Some(inst) && d.get("node_id").and_then(Value::as_str) == Some(node)).and_then(|d| d.get("reason")).and_then(Value::as_str).map(str::to_string)
}

/// OM-01.T1: "A permitted state change activates an applicable template and binds valid contextual roles without a
/// template-specific controller." OM-04.T2: "Conflicting obligations and outcomes use the configured arbitration
/// policy. OMEN does not bypass authoritative validation." Under the composition with EDICT in the world slot:
///
/// - EDICT commits a petty claim about person:p and a grave claim about person:g; at B5 the declared triggers start
///   one suit each, with the claimant bound to the event's subject; a claim committed again about the same person
///   starts nothing (the trigger's repeat policy over its dedup key: one suit per claimant).
/// - Both suits file; their obligations to be heard open. The court opens. The petty suit's obligation has pressed
///   and the grave one's has not, so the petty hearing outranks the grave suit's higher base priority and holds the
///   court; the grave hearing is deferred on the key.
/// - The world validates each award: the petty award uses the court's one sitting and is committed, and the suit is
///   upheld and its obligation fulfilled; the key passes to the grave hearing, whose award the world refuses (no
///   sitting left). The grave suit gets the `refused` outcome: no award is asserted, its obligation stays open, and
///   the world spent one sitting, once.
#[test]
fn declared_triggers_start_two_suits_from_the_world_and_their_conflict_is_arbitrated_and_validated_by_the_world() {
    let mut world = court_world();
    let mut pack = ContentPack::new("example:courts", "1");
    pack.add_graph(suit("example:petty_suit", "example:petty_claim", 10, 1, 30));
    pack.add_graph(suit("example:grave_suit", "example:grave_claim", 20, 6, 30));
    let mut dom = domain(&world, "courts", pack);
    let mut comp = composition(&world, &dom, None);
    world.submit_command(&emit_about("host:claim:p", "example:petty_claim", Some("person:p"))).unwrap();
    world.submit_command(&emit_about("host:claim:g", "example:grave_claim", Some("person:g"))).unwrap();

    // Tick 1: EDICT commits both claims; B4 delivers them; B5 starts one suit for each, binds the claimant from the
    // event's subject, and files both.
    let rep = step(&mut comp, &mut world, &mut dom, 1);
    assert!(dom.instances.len() == 2, "{:?}", dom.activation_trace());
    let by_graph = |g: &str| dom.instances.values().find(|i| i.graph_id == g).unwrap_or_else(|| panic!("no {g}")).instance_id.clone();
    let (petty, grave) = (by_graph("example:petty_suit"), by_graph("example:grave_suit"));
    for (inst, who, claim) in [(&petty, "person:p", "example:petty_claim"), (&grave, "person:g", "example:grave_claim")] {
        let i = &dom.instances[inst];
        assert_eq!(i.context.get("subject"), Some(&s(who)), "the context is the event's subject");
        assert_eq!(i.bindings["example:claimant"].entities, vec![who.to_string()], "the contextual role is bound");
        let event = rep.world_events.iter().find(|e| e.event_type == claim).expect("B4 delivered the claim");
        let decision = dom.activation_trace().iter().find(|d| d.instance_id.as_deref() == Some(inst.as_str())).unwrap();
        assert_eq!((decision.activated, decision.event_id.as_deref()), (true, Some(event.event_id.as_str())), "started by the committed event");
        assert_eq!(occurrence(&dom, inst, FILE).status, OccurrenceStatus::Resolved);
    }
    assert!(rep.routed_requests.is_empty());

    // Tick 2: the petty claim committed again about the same person starts nothing.
    world.submit_command(&emit_about("host:claim:p:again", "example:petty_claim", Some("person:p"))).unwrap();
    step(&mut comp, &mut world, &mut dom, 2);
    assert_eq!(dom.instances.len(), 2, "a second claim about the same person is the same suit");
    let again = dom.activation_trace().last().unwrap();
    assert_eq!((again.graph_id.as_str(), again.activated, again.reason.as_str()), ("example:petty_suit", false, "TRIGGER_REPEAT_EXHAUSTED"), "{again:?}");

    // Tick 3: the court opens. The petty obligation has pressed (one tick after filing), the grave one has not: the
    // petty hearing outranks the grave suit's higher base priority, holds the court, and asks the world for its award.
    world.submit_command(&emit_about("host:court_opens", "example:court_opens", None)).unwrap();
    let rep = step(&mut comp, &mut world, &mut dom, 3);
    assert_eq!(dom.instances[&petty].urgency_adjustments.get(HEARING), Some(&25));
    assert_eq!(dom.instances[&grave].urgency_adjustments.get(HEARING), None);
    let held = occurrence(&dom, &petty, HEARING).clone();
    assert_eq!(held.status, OccurrenceStatus::Active);
    assert_eq!(dom.reservations.get(COURT), Some(&held.occurrence_id), "the petty hearing holds the court");
    assert_eq!(deferred_reason(&rep, &grave, HEARING).as_deref(), Some("EXCLUSION_RESERVED"), "the grave hearing waits on the key");
    let trace = dom.explain_selection(&held.occurrence_id).unwrap();
    let order: Vec<(&str, i64)> = trace.ranking.iter().map(|c| (c.instance_id.as_str(), c.terms.base_priority)).collect();
    assert_eq!(order, vec![(petty.as_str(), 10), (grave.as_str(), 20)], "the pressed obligation outranks the higher base priority");
    let (_, op_petty, sent) = queued(&rep, &world);
    assert_eq!((sent.action_type.as_str(), sent.effective_tick), ("core:consume", Some(4)));
    assert!(!dom.instances[&petty].assertions.values().any(|a| a.proposition == "example:awarded"), "nothing is awarded until the world says so");

    // Tick 4: the world commits the petty award (the court's sitting is used); the suit is upheld and its obligation
    // fulfilled; the key passes to the grave hearing, whose award is routed.
    let rep = step(&mut comp, &mut world, &mut dom, 4);
    assert_eq!(world.command_status(&op_petty).unwrap().status, Status::Completed);
    assert_eq!(world.state().accounts["acct:court"].balance("example:sitting"), 0);
    assert_eq!(occurrence(&dom, &petty, HEARING).outcome_id.as_deref(), Some("upheld"));
    assert!(dom.instances[&petty].assertions.values().any(|a| a.proposition == "example:awarded" && a.active));
    let petty_ob = dom.instances[&petty].obligations.values().next().unwrap();
    assert_eq!((petty_ob.status, petty_ob.disposition.as_deref()), (omen::ObligationStatus::Fulfilled, Some("heard")));
    assert_eq!(dom.instances[&petty].status, InstanceStatus::Resolved);
    let grave_hearing = occurrence(&dom, &grave, HEARING).clone();
    assert_eq!(dom.reservations.get(COURT), Some(&grave_hearing.occurrence_id), "the key passed to the grave hearing");
    let (_, op_grave, sent) = queued(&rep, &world);
    assert_eq!((sent.action_type.as_str(), sent.effective_tick), ("core:consume", Some(5)));

    // Tick 5: the world refuses the grave award (no sitting left). OMEN takes the world's answer: the hearing's
    // `refused` outcome, no award asserted, the obligation still open, the key released.
    step(&mut comp, &mut world, &mut dom, 5);
    let r = world.command_status(&op_grave).unwrap();
    assert_eq!(r.status, Status::Failed, "{r:?}");
    assert_eq!(occurrence(&dom, &grave, HEARING).outcome_id.as_deref(), Some("refused"));
    assert!(!dom.instances[&grave].assertions.values().any(|a| a.proposition == "example:awarded"), "the world refused: nothing is awarded");
    assert_eq!(dom.instances[&grave].obligations.values().next().unwrap().status, omen::ObligationStatus::Open);
    assert_ne!(dom.instances[&grave].status, InstanceStatus::Resolved);
    assert!(dom.reservations.get(COURT).map_or(true, |o| o != &grave_hearing.occurrence_id), "the refused hearing no longer holds the court");
    assert_eq!(world.events().iter().filter(|e| e.event_type == "resource.consumed").count(), 1, "one sitting used, once");
    world.check_invariants().unwrap();
    dom.check_invariants().unwrap();
}

// ------------------------------------------------------------------------------------------------------ OM-04.T1, SYS-05 (EDICT content actions, real OMEN)

/// An EDICT world whose content defines three `example:*` actions (none is a built-in command): lighting a fuelled
/// beacon, answering a lit beacon from a tower, and tending a fuelled beacon as an actor. Stepped once at tick 1 so
/// every entity and individual is committed before the test registers any decision lease or starts its graphs.
fn beacon_world() -> World {
    let mut content = Content::new();
    for action in [
        r#"{"id":"example:light_beacon","command":"core:emit",
            "precondition":{"op":"eq","args":[{"attr":{"entity":{"event_field":"target"},"key":"fuelled"}},{"lit":true}]},
            "effects":[{"type":"core:set_attr","args":{"entity":{"event_field":"target"},"key":"lit","value":{"lit":true}}}]}"#,
        r#"{"id":"example:answer_beacon","command":"core:emit",
            "precondition":{"op":"eq","args":[{"attr":{"entity":{"event_field":"beacon"},"key":"lit"}},{"lit":true}]},
            "effects":[{"type":"core:set_attr","args":{"entity":{"event_field":"target"},"key":"answered","value":{"event_field":"beacon"}}}]}"#,
        r#"{"id":"example:tend_beacon","command":"core:emit",
            "precondition":{"op":"eq","args":[{"attr":{"entity":{"event_field":"target"},"key":"fuelled"}},{"lit":true}]},
            "effects":[
                {"type":"core:set_attr","args":{"entity":{"event_field":"target"},"key":"tended_by","value":{"event_field":"actor_id"}}},
                {"type":"core:set_attr","args":{"entity":{"event_field":"target"},"key":"lit","value":{"lit":true}}}
            ]}"#,
    ] {
        content.add_action(&nexus::json::parse(action).unwrap()).unwrap();
    }
    let mut world = World::create(WorldConfig::new("developments", 1), content).unwrap();
    for c in [
        cmd("setup:keeper", "core:create_individual", Value::map([("id", s("person:keeper")), ("display_name", s("Keeper"))])),
        cmd("setup:b1", "core:create_entity", Value::map([("id", s("beacon:1")), ("type", s("site")), ("attrs", Value::map([("fuelled", true.into()), ("lit", false.into())]))])),
        cmd("setup:b2", "core:create_entity", Value::map([("id", s("beacon:2")), ("type", s("site")), ("attrs", Value::map([("fuelled", false.into()), ("lit", false.into())]))])),
        cmd("setup:t1", "core:create_entity", Value::map([("id", s("tower:1")), ("type", s("site")), ("attrs", Value::map([]))])),
    ] {
        assert_eq!(world.submit_command(&c).unwrap().status, Status::Queued);
    }
    world.step().unwrap();
    world
}

fn entity_attr(world: &World, entity: &str, key: &str) -> Option<Value> {
    world.state().entities.get(entity)?.attrs.get(key).cloned()
}

/// Development A: on `trigger_event`, asks the world for the content action `action_type` on `target` (no actor).
fn light_beacon_graph(graph_id: &str, trigger_event: &str, action_type: &str, target: &str) -> GraphDef {
    let mut g = GraphDef::new(graph_id, 1);
    g.completion_condition = CondExpr::NodeOutcomeIs { node_id: "example:light".into(), outcome_id: "lit".into() };
    let mut n = NodeDef::new("example:light", "arc", NodeKind::WorldAction);
    n.eligibility = CondExpr::EventOccurred { event_type: trigger_event.into() };
    n.start_effects = vec![NarrativeEffect::RequestWorldAction {
        action_type: action_type.into(),
        actor_role: None,
        parameters: Value::map([("target", s(target))]),
    }];
    n.outcomes = vec![
        OutcomeDef { id: "lit".into(), when: CondExpr::RequestResultIs { expected: "completed".into() }, order: Some(1), effects: vec![] },
        OutcomeDef { id: "refused".into(), when: CondExpr::RequestResultIs { expected: "failed".into() }, order: Some(2), effects: vec![] },
    ];
    g.add_node(n);
    g
}

/// Development B: becomes eligible only once the world commits `example:light_beacon` and sets the context beacon's
/// `lit` attribute to true; then asks the world for `example:answer_beacon` and resolves when EDICT commits it.
fn answer_beacon_graph() -> GraphDef {
    let mut g = GraphDef::new("example:beacon_response", 1);
    let mut beacon = RoleDef::dynamic("example:beacon", "site");
    beacon.mode = RoleMode::Context("beacon_id".into());
    beacon.replacement_allowed = false;
    g.add_role(beacon);
    g.completion_condition = CondExpr::NodeOutcomeIs { node_id: "example:answer".into(), outcome_id: "answered".into() };
    let mut n = NodeDef::new("example:answer", "arc", NodeKind::WorldAction);
    n.roles = vec!["example:beacon".into()];
    n.eligibility = CondExpr::All(vec![
        CondExpr::EventOccurred { event_type: "example:light_beacon".into() },
        CondExpr::EntityAttrEquals { role: "example:beacon".into(), key: "lit".into(), value: true.into() },
    ]);
    n.start_effects = vec![NarrativeEffect::RequestWorldAction {
        action_type: "example:answer_beacon".into(),
        actor_role: None,
        parameters: Value::map([("target", s("tower:1")), ("beacon", s("beacon:1"))]),
    }];
    n.outcomes = vec![
        OutcomeDef {
            id: "answered".into(),
            when: CondExpr::RequestResultIs { expected: "completed".into() },
            order: Some(1),
            effects: vec![NarrativeEffect::EstablishAssertion { proposition: "example:beacon_answered".into(), perspective: "settlement".into() }],
        },
        OutcomeDef { id: "refused".into(), when: CondExpr::RequestResultIs { expected: "failed".into() }, order: Some(2), effects: vec![] },
    ];
    g.add_node(n);
    g
}

/// OM-04.T1 ("A committed outcome of one development changes the eligibility or resolution of another through shared
/// state") and SYS-05 ("The development uses public interfaces to request any further state change") with real OMEN
/// requesting EDICT *content actions* (not built-in commands; EDICT §14.2, NEXUS §12.3):
///
/// - EDICT's `Provider::describe().schemas` lists its content actions (`example:light_beacon`, `example:answer_beacon`).
/// - An unregistered action is refused at B6 (`UNKNOWN_REFERENCE`) and never reaches EDICT.
/// - On an unfuelled beacon (`beacon:2`), EDICT queues `example:light_beacon` and fails it `PRECONDITION_FAILED` at
///   its tick: `lit` stays false, no `example:light_beacon` event is committed, A fails `refused`, and B stays
///   ineligible.
/// - On a fuelled beacon (`beacon:1`), A requests `example:light_beacon`, EDICT commits it and sets `beacon:1.lit =
///   true`, A resolves `lit`, and B becomes eligible on that committed event and shared attribute, requests
///   `example:answer_beacon`, and resolves `answered` once EDICT commits `tower:1.answered = "beacon:1"`.
#[test]
fn a_development_requests_an_edict_content_action_and_another_resolves_on_the_committed_event() {
    let mut world = beacon_world();
    let schemas = Provider::describe(&world).schemas;
    for action in ["example:light_beacon", "example:answer_beacon"] {
        assert!(schemas.iter().any(|x| x == action), "EDICT registers content action {action}: {schemas:?}");
        assert!(!edict::ops::COMMAND_TYPES.contains(&action) && action != edict::ops::EMIT, "{action} is a content action, not a built-in command");
    }

    let mut pack = ContentPack::new("example:beacons", "1");
    pack.add_graph(light_beacon_graph("example:light_unknown", "example:try_unknown", "example:no_such_action", "beacon:1"));
    pack.add_graph(light_beacon_graph("example:light_unfuelled", "example:try_unfuelled", "example:light_beacon", "beacon:2"));
    pack.add_graph(light_beacon_graph("example:light_fuelled", "example:alarm", "example:light_beacon", "beacon:1"));
    pack.add_graph(answer_beacon_graph());
    let mut dom = domain(&world, "beacons", pack);
    let a_unknown = dom.instantiate_graph("example:light_unknown", BTreeMap::new(), "start:unknown").unwrap();
    let a_unfuelled = dom.instantiate_graph("example:light_unfuelled", BTreeMap::new(), "start:unfuelled").unwrap();
    let a_fuelled = dom.instantiate_graph("example:light_fuelled", BTreeMap::new(), "start:fuelled").unwrap();
    let b = dom.instantiate_graph("example:beacon_response", BTreeMap::from([("beacon_id".into(), s("beacon:1"))]), "start:b").unwrap();
    let mut comp = composition(&world, &dom, None);

    // Tick 2: an undefined content action is refused at B6 (UNKNOWN_REFERENCE); EDICT never sees it.
    world.submit_command(&cmd("host:unknown", "core:emit", Value::map([("event_type", s("example:try_unknown"))]))).unwrap();
    let rep = step(&mut comp, &mut world, &mut dom, 2);
    let req_unknown = occurrence(&dom, &a_unknown, "example:light").request_ids[0].clone();
    assert_eq!(rep.routed_requests.len(), 1, "{:?}", rep.routed_requests);
    assert_eq!(
        (text(&rep.routed_requests[0], "request_id"), text(&rep.routed_requests[0], "outcome")),
        (req_unknown.as_str(), "UNKNOWN_REFERENCE")
    );
    assert_eq!(occurrence(&dom, &a_unknown, "example:light").outcome_id.as_deref(), Some("refused"));
    assert_eq!(world.command_status(&format!("{SESSION}:request:{req_unknown}")).unwrap_err().code, ErrorCode::UnknownReference);
    assert!(dom.instances[&b].occurrences.is_empty(), "B stays ineligible");

    // Tick 3: A requests `example:light_beacon` for unfuelled beacon:2; B6 routes it queued for tick 4.
    world.submit_command(&cmd("host:unfuelled", "core:emit", Value::map([("event_type", s("example:try_unfuelled"))]))).unwrap();
    let rep = step(&mut comp, &mut world, &mut dom, 3);
    let (req_bad, op_bad, sent_bad) = queued(&rep, &world);
    assert_eq!((sent_bad.action_type.as_str(), sent_bad.effective_tick), ("example:light_beacon", Some(4)));
    assert_eq!(sent_bad.parameters.get("target"), Some(&s("beacon:2")));

    // Tick 4: EDICT checks the precondition and refuses beacon:2; no event, no attr change, B still ineligible.
    step(&mut comp, &mut world, &mut dom, 4);
    let r_bad = world.command_status(&op_bad).unwrap();
    assert_eq!((r_bad.status, r_bad.code), (Status::Failed, Some(ErrorCode::PreconditionFailed)), "{r_bad:?}");
    assert_eq!(entity_attr(&world, "beacon:2", "lit"), Some(false.into()));
    assert_eq!(world.events().iter().filter(|e| e.event_type == "example:light_beacon").count(), 0);
    assert_eq!(dom.outbox[&req_bad].status, RequestStatus::Failed);
    assert_eq!(occurrence(&dom, &a_unfuelled, "example:light").outcome_id.as_deref(), Some("refused"));
    assert!(dom.instances[&b].occurrences.is_empty(), "a refused content action does not open B");

    // Tick 5: alarm fires; A selects and requests `example:light_beacon` on fuelled beacon:1; B6 routes it for tick 6.
    world.submit_command(&cmd("host:alarm", "core:emit", Value::map([("event_type", s("example:alarm"))]))).unwrap();
    let rep = step(&mut comp, &mut world, &mut dom, 5);
    let (req_a, op_a, sent_a) = queued(&rep, &world);
    assert_eq!(req_a, occurrence(&dom, &a_fuelled, "example:light").request_ids[0]);
    assert_eq!(
        (sent_a.action_type.as_str(), sent_a.effective_tick, sent_a.actor_ref.as_deref()),
        ("example:light_beacon", Some(6), None)
    );
    assert_eq!(sent_a.parameters.get("target"), Some(&s("beacon:1")));
    assert_eq!(entity_attr(&world, "beacon:1", "lit"), Some(false.into()), "not committed before tick 6");
    assert!(dom.instances[&b].occurrences.is_empty(), "B is not eligible before EDICT commits A's content action");

    // Tick 6: EDICT commits `example:light_beacon` and sets beacon:1.lit = true; A resolves `lit`; at B5 B becomes
    // eligible on that committed event and shared attribute, selects, and requests `example:answer_beacon` for tick 7.
    let before = world.events().len();
    let rep = step(&mut comp, &mut world, &mut dom, 6);
    let lit_ev = committed(&world, before, "example:light_beacon");
    assert_eq!(lit_ev.tick, 6);
    assert_eq!(world.command_status(&op_a).unwrap().status, Status::Completed);
    assert_eq!(entity_attr(&world, "beacon:1", "lit"), Some(true.into()), "EDICT applied the content action's effect");
    assert_eq!(dom.outbox[&req_a].status, RequestStatus::Completed);
    assert_eq!(occurrence(&dom, &a_fuelled, "example:light").outcome_id.as_deref(), Some("lit"));
    assert_eq!(dom.instances[&a_fuelled].status, InstanceStatus::Resolved);
    let occ_b = occurrence(&dom, &b, "example:answer");
    assert_eq!((occ_b.status, occ_b.selected_tick), (OccurrenceStatus::Active, 6), "B became eligible on the committed content action");
    let (req_b, op_b, sent_b) = queued(&rep, &world);
    assert_eq!(req_b, occ_b.request_ids[0]);
    assert_eq!((sent_b.action_type.as_str(), sent_b.effective_tick), ("example:answer_beacon", Some(7)));

    // Tick 7: EDICT commits `example:answer_beacon` and sets tower:1.answered = "beacon:1"; B resolves `answered`.
    let before = world.events().len();
    step(&mut comp, &mut world, &mut dom, 7);
    assert_eq!(committed(&world, before, "example:answer_beacon").tick, 7);
    assert_eq!(world.command_status(&op_b).unwrap().status, Status::Completed);
    assert_eq!(entity_attr(&world, "tower:1", "answered"), Some(s("beacon:1")), "B's content action committed its effect");
    assert_eq!(dom.outbox[&req_b].status, RequestStatus::Completed);
    let occ_b = occurrence(&dom, &b, "example:answer");
    assert_eq!((occ_b.status, occ_b.outcome_id.as_deref()), (OccurrenceStatus::Resolved, Some("answered")));
    assert_eq!(dom.instances[&b].status, InstanceStatus::Resolved);
    assert!(dom.instances[&b].assertions.values().any(|x| x.proposition == "example:beacon_answered" && x.active));
    assert_eq!(world.events().iter().filter(|e| e.event_type == "example:light_beacon").count(), 1);
    assert_eq!(world.events().iter().filter(|e| e.event_type == "example:answer_beacon").count(), 1);
    world.check_invariants().unwrap();
    dom.check_invariants().unwrap();
}

/// An agency collector that holds an actor's decision lease: refuses narrative motivation requests by default,
/// records every request put to it, emits any queued agency intents at B2, and records every outcome receipt.
struct LeasedAgency {
    answer: InterventionDecision,
    asked: Vec<NarrativeRequest>,
    next_intents: Vec<Intent>,
    outcomes: Vec<Receipt>,
}

impl LeasedAgency {
    fn new(answer: InterventionDecision) -> Self {
        Self { answer, asked: Vec::new(), next_intents: Vec::new(), outcomes: Vec::new() }
    }
}

impl DecisionCollector for LeasedAgency {
    fn collect_decisions(&mut self, _tx_id: &str, _tick: Tick, _world: &dyn Provider, _observer: &Observer, _budget: usize) -> Result<Vec<Intent>> {
        Ok(std::mem::take(&mut self.next_intents))
    }
    fn commit_decisions(&mut self, _tx_id: &str) -> Result<()> {
        Ok(())
    }
    fn abort_decisions(&mut self, _tx_id: &str) -> Result<()> {
        Ok(())
    }
    fn observe_events(&mut self, _events: &[nexus::Shared<Event>]) -> Result<()> {
        Ok(())
    }
    fn apply_outcome(&mut self, receipt: &Receipt) -> Result<()> {
        self.outcomes.push(receipt.clone());
        Ok(())
    }
    fn narrative_request(&mut self, req: &NarrativeRequest) -> Result<InterventionDecision> {
        self.asked.push(req.clone());
        Ok(self.answer.clone())
    }
}

/// Development A (actor-bound content action): binds its keeper from context and, on `trigger_event`, asks the world
/// for `example:tend_beacon` naming that actor (so the pending request carries `actor_id` and `graph_id`).
fn tend_beacon_graph(graph_id: &str, trigger_event: &str, target: &str) -> GraphDef {
    let mut g = GraphDef::new(graph_id, 1);
    let mut keeper = RoleDef::dynamic("example:keeper", "individual");
    keeper.mode = RoleMode::Context("keeper_id".into());
    keeper.replacement_allowed = false;
    g.add_role(keeper);
    g.completion_condition = CondExpr::NodeOutcomeIs { node_id: "example:tend".into(), outcome_id: "tended".into() };
    let mut n = NodeDef::new("example:tend", "arc", NodeKind::WorldAction);
    n.roles = vec!["example:keeper".into()];
    n.eligibility = CondExpr::EventOccurred { event_type: trigger_event.into() };
    n.start_effects = vec![NarrativeEffect::RequestWorldAction {
        action_type: "example:tend_beacon".into(),
        actor_role: Some("example:keeper".into()),
        parameters: Value::map([("target", s(target))]),
    }];
    n.outcomes = vec![
        OutcomeDef { id: "tended".into(), when: CondExpr::RequestResultIs { expected: "completed".into() }, order: Some(1), effects: vec![] },
        OutcomeDef { id: "refused".into(), when: CondExpr::RequestResultIs { expected: "failed".into() }, order: Some(2), effects: vec![] },
    ];
    g.add_node(n);
    g
}

/// Development B: becomes eligible and resolves only once the world commits `example:tend_beacon` and records
/// `beacon:1` as lit and tended by `person:keeper`.
fn watch_logged_graph() -> GraphDef {
    let mut g = GraphDef::new("example:watch_logged", 1);
    let mut beacon = RoleDef::dynamic("example:beacon", "site");
    beacon.mode = RoleMode::Context("beacon_id".into());
    beacon.replacement_allowed = false;
    g.add_role(beacon);
    g.completion_condition = CondExpr::NodeOutcomeIs { node_id: "example:log_watch".into(), outcome_id: "logged".into() };
    let mut n = NodeDef::new("example:log_watch", "arc", NodeKind::Observe);
    n.roles = vec!["example:beacon".into()];
    n.eligibility = CondExpr::All(vec![
        CondExpr::EventOccurred { event_type: "example:tend_beacon".into() },
        CondExpr::EntityAttrEquals { role: "example:beacon".into(), key: "tended_by".into(), value: s("person:keeper") },
        CondExpr::EntityAttrEquals { role: "example:beacon".into(), key: "lit".into(), value: true.into() },
    ]);
    n.outcomes = vec![OutcomeDef {
        id: "logged".into(),
        when: CondExpr::Lit(TriBool::True),
        order: Some(1),
        effects: vec![NarrativeEffect::EstablishAssertion { proposition: "example:watch_confirmed".into(), perspective: "settlement".into() }],
    }];
    g.add_node(n);
    g
}

/// OM-04.T1 + NEXUS §14 + ED-A020: a real OMEN development requests an EDICT content action naming an actor
/// (`person:keeper`) whose decision lease EDICT has granted to another holder (`agency:1`):
///
/// - Without execution authority, B6 puts the request to `agency:1`, which refuses; nothing reaches EDICT and B
///   stays ineligible.
/// - Once `example:keeper_watch` holds execution authority over `example:tend_beacon` for `person:keeper`, B6 sends
///   its request straight to EDICT (without asking `agency:1`), EDICT validates the partitioned execution scope and
///   precondition and commits `example:tend_beacon` as `person:keeper` (setting `tended_by = "person:keeper"` and
///   `lit = true`), A resolves `tended`, and B becomes eligible and resolves `logged` on that committed event.
/// - While the assignment stands: `agency:1`'s own intent of `example:tend_beacon` for `person:keeper` is refused
///   `NOT_AUTHORISED` at B3, while `agency:1`'s decision authority for `person:keeper`'s other operations still
///   commits; an un-authorised issuer naming `person:keeper` is still refused `NOT_AUTHORISED` by EDICT's lease
///   fence; and an unfuelled beacon still fails EDICT's precondition.
/// - Once the execution assignment is released, a new request from `example:keeper_watch` is put back to `agency:1`.
#[test]
fn a_development_with_execution_authority_commits_a_content_action_for_a_leased_actor_and_opens_another_development() {
    let mut world = beacon_world();
    // Grant person:keeper's decision lease at EDICT to agency:1 (as a host session does, ED-A020).
    let reg = world
        .submit_command(&cmd(
            "setup:lease:keeper",
            "core:register_decision_provider",
            Value::map([("scope", s("person:keeper")), ("provider", s("agency:1"))]),
        ))
        .unwrap();
    assert_eq!(reg.status, Status::Completed, "{reg:?}");
    assert_eq!(reg.authority_revision.as_deref(), Some("epoch:1"));

    let mut pack = ContentPack::new("example:leased_beacons", "1");
    pack.add_graph(tend_beacon_graph("example:keeper_unassigned", "example:duty_unassigned", "beacon:1"));
    pack.add_graph(tend_beacon_graph("example:keeper_watch", "example:duty_fuelled", "beacon:1"));
    pack.add_graph(tend_beacon_graph("example:keeper_unfuelled", "example:duty_unfuelled", "beacon:2"));
    pack.add_graph(watch_logged_graph());
    let mut dom = domain(&world, "leased", pack);
    let keeper_ctx = BTreeMap::from([("keeper_id".into(), s("person:keeper"))]);
    let a_unassigned = dom.instantiate_graph("example:keeper_unassigned", keeper_ctx.clone(), "start:unassigned").unwrap();
    let a_watch = dom.instantiate_graph("example:keeper_watch", keeper_ctx.clone(), "start:watch").unwrap();
    let b = dom.instantiate_graph("example:watch_logged", BTreeMap::from([("beacon_id".into(), s("beacon:1"))]), "start:b").unwrap();
    let mut comp = composition(&world, &dom, Some("agency:1"));
    let mut agency = LeasedAgency::new(InterventionDecision::Refuse { reason: "AGENCY_DECLINES".into() });
    let obs = Observer::unrestricted("host");

    // Tick 2: without execution authority, B6 asks agency:1, which refuses; nothing reaches EDICT and B does not open.
    world.submit_command(&cmd("host:unassigned", "core:emit", Value::map([("event_type", s("example:duty_unassigned"))]))).unwrap();
    let rep = comp.step_tick(&mut world, Some(&mut agency), Some(&mut dom), &obs, 2, 100).unwrap();
    assert_eq!(agency.asked.len(), 1);
    assert_eq!(
        (agency.asked[0].class, agency.asked[0].actor_id.as_deref(), agency.asked[0].action_type.as_str()),
        (InterventionClass::RequestMotivation, Some("person:keeper"), "example:tend_beacon")
    );
    let req_unassigned = occurrence(&dom, &a_unassigned, "example:tend").request_ids[0].clone();
    assert_eq!(text(&rep.routed_requests[0], "outcome"), "refused:AGENCY_DECLINES");
    assert_eq!(world.command_status(&format!("{SESSION}:request:{req_unassigned}")).unwrap_err().code, ErrorCode::UnknownReference);
    assert_eq!(entity_attr(&world, "beacon:1", "tended_by"), None);
    assert!(dom.instances[&b].occurrences.is_empty());

    // Assign execution authority over `example:tend_beacon` for `person:keeper` to `example:keeper_watch` (and also
    // for the unfuelled check's graph on a separate tick later).
    comp.assign_execution_authority("example:tend_beacon", Some("person:keeper"), "example:keeper_watch").unwrap();

    // Tick 3: agency:1 submits both `example:tend_beacon` (fenced at B3!) and `core:emit` (still agency:1's decision
    // authority!) for person:keeper; meanwhile `example:duty_fuelled` triggers `example:keeper_watch`, whose request
    // goes directly to EDICT without asking agency:1.
    agency.next_intents = vec![
        Intent {
            operation_id: "agency:tend:fenced".into(),
            issuer_id: "agency:1".into(),
            actor_ref: Some("person:keeper".into()),
            action_type: "example:tend_beacon".into(),
            schema_version: 1,
            effective_tick: Some(3),
            expected_revisions: Default::default(),
            execution_epoch: Some(1),
            parameters: Value::map([("target", s("beacon:1"))]),
        },
        Intent {
            operation_id: "agency:patrol:ok".into(),
            issuer_id: "agency:1".into(),
            actor_ref: Some("person:keeper".into()),
            action_type: "core:emit".into(),
            schema_version: 1,
            effective_tick: Some(3),
            expected_revisions: Default::default(),
            execution_epoch: Some(1),
            parameters: Value::map([("event_type", s("example:keeper_patrol"))]),
        },
    ];
    world.submit_command(&cmd("host:duty", "core:emit", Value::map([("event_type", s("example:duty_fuelled"))]))).unwrap();
    let rep = comp.step_tick(&mut world, Some(&mut agency), Some(&mut dom), &obs, 3, 100).unwrap();
    // B3 refused agency:1's `example:tend_beacon` and let agency:1's `core:emit` through.
    let fenced_rc = agency.outcomes.iter().find(|r| r.operation_id == "agency:tend:fenced").expect("agency told of B3 refusal");
    assert_eq!((fenced_rc.status, fenced_rc.code), (Status::Rejected, Some(ErrorCode::NotAuthorised)), "{fenced_rc:?}");
    assert_eq!(world.command_status("agency:tend:fenced").unwrap_err().code, ErrorCode::UnknownReference, "fenced intent never reached EDICT");
    assert_eq!(world.command_status("agency:patrol:ok").unwrap().status, Status::Completed, "agency:1 still decides person:keeper's other actions");
    // B6 routed `example:keeper_watch`'s request straight to EDICT without asking agency:1.
    assert_eq!(agency.asked.len(), 1, "agency:1 was NOT asked for the assigned graph's direct execution");
    let (req_a, op_a, sent_a) = queued(&rep, &world);
    assert_eq!(req_a, occurrence(&dom, &a_watch, "example:tend").request_ids[0]);
    assert_eq!(
        (sent_a.action_type.as_str(), sent_a.actor_ref.as_deref(), sent_a.issuer_id.as_str(), sent_a.execution_epoch, sent_a.effective_tick),
        ("example:tend_beacon", Some("person:keeper"), format!("{SESSION}:narrative").as_str(), Some(1), Some(4)),
        "B6 registered the partitioned execution lease and sent its epoch"
    );
    assert_eq!(entity_attr(&world, "beacon:1", "tended_by"), None, "not committed before tick 4");
    assert!(dom.instances[&b].occurrences.is_empty(), "B not eligible before commit");

    // Tick 4: EDICT commits `example:tend_beacon` as person:keeper; A resolves `tended`; B becomes eligible on that
    // committed event and shared attributes and resolves `logged`.
    let before = world.events().len();
    comp.step_tick(&mut world, Some(&mut agency), Some(&mut dom), &obs, 4, 100).unwrap();
    let tended_ev = committed(&world, before, "example:tend_beacon");
    assert_eq!((tended_ev.tick, tended_ev.actor_id.as_deref()), (4, Some("person:keeper")));
    assert_eq!(world.command_status(&op_a).unwrap().status, Status::Completed);
    assert_eq!(entity_attr(&world, "beacon:1", "tended_by"), Some(s("person:keeper")));
    assert_eq!(entity_attr(&world, "beacon:1", "lit"), Some(true.into()));
    assert_eq!(dom.outbox[&req_a].status, RequestStatus::Completed);
    assert_eq!(occurrence(&dom, &a_watch, "example:tend").outcome_id.as_deref(), Some("tended"));
    assert_eq!(dom.instances[&a_watch].status, InstanceStatus::Resolved);
    let occ_b = occurrence(&dom, &b, "example:log_watch");
    assert_eq!((occ_b.status, occ_b.selected_tick, occ_b.outcome_id.as_deref()), (OccurrenceStatus::Resolved, 4, Some("logged")));
    assert_eq!(dom.instances[&b].status, InstanceStatus::Resolved);
    assert!(dom.instances[&b].assertions.values().any(|x| x.proposition == "example:watch_confirmed" && x.active));

    // EDICT's lease fence still refuses both an unauthorised issuer and the whole-actor lease holder on the
    // partitioned operation while the partition stands.
    for (op_id, issuer, epoch) in [("rogue:tend", "rogue:issuer", None), ("agency:direct:tend", "agency:1", Some(1))] {
        let refused = world
            .submit_command(&Intent {
                operation_id: op_id.into(),
                issuer_id: issuer.into(),
                actor_ref: Some("person:keeper".into()),
                action_type: "example:tend_beacon".into(),
                schema_version: 1,
                effective_tick: Some(5),
                expected_revisions: Default::default(),
                execution_epoch: epoch,
                parameters: Value::map([("target", s("beacon:1"))]),
            })
            .unwrap();
        assert_eq!((refused.status, refused.code), (Status::Rejected, Some(ErrorCode::NotAuthorised)), "{op_id}: {refused:?}");
    }

    // Tick 5: release execution authority. B3 revokes the partition at EDICT (I-14), a new request from
    // `example:keeper_watch` goes back to agency:1, a stale epoch-1 narrative command is refused by EDICT, and
    // agency:1's whole-actor lease covers `example:tend_beacon` again.
    comp.release_execution_authority("example:tend_beacon", Some("person:keeper")).unwrap();
    let a_after_release = dom.instantiate_graph("example:keeper_watch", keeper_ctx.clone(), "start:after_release").unwrap();
    world.submit_command(&cmd("host:duty:again", "core:emit", Value::map([("event_type", s("example:duty_fuelled"))]))).unwrap();
    let rep = comp.step_tick(&mut world, Some(&mut agency), Some(&mut dom), &obs, 5, 100).unwrap();
    assert_eq!(agency.asked.len(), 2, "after release, the graph's request goes back to agency:1");
    let req_after = occurrence(&dom, &a_after_release, "example:tend").request_ids[0].clone();
    assert_eq!(text(&rep.routed_requests[0], "outcome"), "refused:AGENCY_DECLINES");
    assert_eq!(world.command_status(&format!("{SESSION}:request:{req_after}")).unwrap_err().code, ErrorCode::UnknownReference);
    let stale = world
        .submit_command(&Intent {
            operation_id: "narrative:stale:epoch1".into(),
            issuer_id: format!("{SESSION}:narrative"),
            actor_ref: Some("person:keeper".into()),
            action_type: "example:tend_beacon".into(),
            schema_version: 1,
            effective_tick: Some(6),
            expected_revisions: Default::default(),
            execution_epoch: Some(1),
            parameters: Value::map([("target", s("beacon:1"))]),
        })
        .unwrap();
    assert_eq!((stale.status, stale.code), (Status::Rejected, Some(ErrorCode::NotAuthorised)), "revoked epoch 1 must not pass: {stale:?}");
    // Tick 6: with the partition revoked, agency:1's own intent of `example:tend_beacon` for person:keeper commits
    // again under its whole-actor lease (epoch 1) through the composition.
    agency.next_intents = vec![Intent {
        operation_id: "agency:tend:restored".into(),
        issuer_id: "agency:1".into(),
        actor_ref: Some("person:keeper".into()),
        action_type: "example:tend_beacon".into(),
        schema_version: 1,
        effective_tick: Some(6),
        expected_revisions: Default::default(),
        execution_epoch: Some(1),
        parameters: Value::map([("target", s("beacon:1"))]),
    }];
    comp.step_tick(&mut world, Some(&mut agency), Some(&mut dom), &obs, 6, 100).unwrap();
    assert_eq!(
        world.command_status("agency:tend:restored").unwrap().status,
        Status::Completed,
        "revocation returns example:tend_beacon to agency:1's whole-actor lease"
    );

    // Tick 7-8: reassign to `example:keeper_unfuelled` (re-granting the partition at epoch 2) and verify EDICT still
    // enforces the precondition on unfuelled beacon:2.
    comp.assign_execution_authority("example:tend_beacon", Some("person:keeper"), "example:keeper_unfuelled").unwrap();
    let a_bad = dom.instantiate_graph("example:keeper_unfuelled", keeper_ctx, "start:unfuelled").unwrap();
    world.submit_command(&cmd("host:duty:bad", "core:emit", Value::map([("event_type", s("example:duty_unfuelled"))]))).unwrap();
    let rep = comp.step_tick(&mut world, Some(&mut agency), Some(&mut dom), &obs, 7, 100).unwrap();
    assert_eq!(agency.asked.len(), 2, "direct execution does not ask agency:1");
    let (req_bad, op_bad, sent_bad) = queued(&rep, &world);
    assert_eq!(sent_bad.execution_epoch, Some(2), "re-grant after revocation strictly increments the partition epoch");
    comp.step_tick(&mut world, Some(&mut agency), Some(&mut dom), &obs, 8, 100).unwrap();
    let r_bad = world.command_status(&op_bad).unwrap();
    assert_eq!((r_bad.status, r_bad.code), (Status::Failed, Some(ErrorCode::PreconditionFailed)), "{r_bad:?}");
    assert_eq!(entity_attr(&world, "beacon:2", "tended_by"), None);
    assert_eq!(dom.outbox[&req_bad].status, RequestStatus::Failed);
    assert_eq!(occurrence(&dom, &a_bad, "example:tend").outcome_id.as_deref(), Some("refused"));

    assert_eq!(world.events().iter().filter(|e| e.event_type == "example:tend_beacon").count(), 2);
    world.check_invariants().unwrap();
    dom.check_invariants().unwrap();
}
