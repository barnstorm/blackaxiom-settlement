//! Agency over a real world (BA-CAR-001 AN-01, SYS-03 and AN-07; ANIMUS addendum A5, A11; NEXUS 7, 11, 13).
//!
//! AN-01 and SYS-03 run under the contract-only composition: EDICT fills the world slot, ANIMUS the agency slot, and
//! `nexus::Composition` drives the tick (B2 collect, B3 the world's tick, B4 the world's events and receipts back to
//! the agency). Who decides for each member is registered in NEXUS (AUTH-005) and with the world (ED-A020). The host
//! is the collective's sensor: it reads the world's facts through the contract under the collective's own observer
//! and tells the collective what it may know (A5.1: a collective's shared observations; it is not given its members'
//! private beliefs).
//!
//! AN-07 runs with the world as the kernel's own provider (`animus::NexusWorld` over EDICT through the contract, with
//! EDICT's reservation contract handed over, NEXUS 13): a proposal's reservations are EDICT's, and the commitment is
//! the proposer's world action, which the host carries out as the executor and EDICT commits or refuses.
//!
//! The names are shared (rule 2): an actor's action is the world's content action of the same id; the actors are the
//! world's individuals by their ids; the predicates the collective is told are the world's.

use animus::agency::{AssignmentStatus, CollectiveAgent, CollectiveFailurePolicy, ProposalStatus};
use animus::beliefs::Observation;
use animus::decision::{DecisionAnswer, DecisionRequest, ASSIGNMENT_ACCEPT, ASSIGNMENT_DECLINE};
use animus::kernel::{AnimusKernel, KernelConfig};
use animus::motivation::{AgentActionDef, GoalDef};
use animus::nexus_world::NexusWorld;
use animus::types::{ActionIntent, ActionOutcome, AgentRecord, IntentStatus};
use animus::vocabulary::negotiation;
use edict::{Content, ResourceDef, World, WorldConfig};
use nexus::{Composition, ErrorCode, Fact, Intent, Observer, Provider, Receipt, SharedQuery, Slots, Status, TickReport, Value};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

const SESSION: &str = "settlement:agency";
const WATCH: &str = "collective:watch";

fn s(x: &str) -> Value {
    x.into()
}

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

fn submit_ok(w: &mut World, i: Intent) {
    let r = Provider::submit(w, &i).unwrap();
    assert!(matches!(r.status, Status::Queued | Status::Completed), "{r:?}");
}

// ======================================================================================================= AN-01, SYS-03

/// The world of the watch: the guards, each with the actions the world denies it (`core:grant_authority` with effect
/// `deny`: the world's authority over an actor's intent), the gate store's empty account of planks, and two threats
/// as world facts the world reads to different observers: the gate's to the watch, the vault's to the treasury alone.
fn watch_world(guards: &[(&str, &[&str])], planks: i64) -> World {
    let mut content = Content::new();
    let mut plank = ResourceDef::new("example:plank").unwrap();
    plank.conserved = true;
    content.add_resource_def(plank).unwrap();
    for action in [
        r#"{"id":"example:inspect_gate","command":"core:emit"}"#,
        r#"{"id":"example:bar_gate","command":"core:consume","parameters":{"account":{"lit":"acct:gate_store"},"resource":{"lit":"example:plank"},"quantity":{"lit":1}}}"#,
        r#"{"id":"example:bar_gate_backup","command":"core:emit"}"#,
    ] {
        content.add_action(&nexus::json::parse(action).unwrap()).unwrap();
    }
    let mut w = World::create(WorldConfig::new("watch", 5), content).unwrap();
    for (id, _) in guards {
        submit_ok(&mut w, cmd(&format!("setup:{id}"), "core:create_individual", Value::map([("id", s(id)), ("display_name", s(id))])));
    }
    for (id, denied) in guards {
        for (n, action) in denied.iter().enumerate() {
            submit_ok(&mut w, cmd(&format!("setup:deny:{id}:{n}"), "core:grant_authority", Value::map([("subject", s(id)), ("action", s(action)), ("effect", s("deny"))])));
        }
    }
    // The watch as the world holds it: an institution whose members are the guards. It is the group the watch's
    // assignments are scoped to, and the world's membership is what validates the watch's right to assign to a guard
    // (A5.2: "The registered group or world authority must validate the issuer's rights").
    submit_ok(&mut w, cmd("setup:watch", "core:create_institution", Value::map([("id", s(WATCH)), ("name", s("The watch"))])));
    for (id, _) in guards {
        submit_ok(&mut w, cmd(&format!("setup:member:{id}"), "core:add_member", Value::map([("institution", s(WATCH)), ("individual", s(id))])));
    }
    submit_ok(&mut w, cmd("setup:store", "core:create_entity", Value::map([("id", s("store:gate")), ("type", s("example:store"))])));
    submit_ok(&mut w, cmd("setup:store_account", "core:create_account", Value::map([("id", s("acct:gate_store")), ("owner", s("store:gate"))])));
    if planks > 0 {
        submit_ok(&mut w, cmd("setup:planks", "core:produce", Value::map([("account", s("acct:gate_store")), ("resource", s("example:plank")), ("quantity", planks.into())])));
    }
    submit_ok(&mut w, cmd("setup:define", "core:define_fact", Value::map([("predicate", s("threat")), ("cardinality", s("one"))])));
    submit_ok(&mut w, cmd("setup:gate", "core:assert_fact", Value::map([("id", s("fact:gate")), ("subject", s("gate")), ("predicate", s("threat")), ("value", true.into()), ("visibility", s("example:watch"))])));
    submit_ok(&mut w, cmd("setup:vault", "core:assert_fact", Value::map([("id", s("fact:vault")), ("subject", s("vault")), ("predicate", s("threat")), ("value", true.into()), ("visibility", s("example:treasury"))])));
    w.step().unwrap();
    for id in ["setup:watch", "setup:store", "setup:store_account", "setup:define", "setup:gate", "setup:vault"] {
        assert_eq!(w.command_status(id).unwrap().status, Status::Completed, "{:?}", w.command_status(id));
    }
    w
}

fn goal(id: &str, priority_class: i64, eligible: &str, desired: &str) -> GoalDef {
    GoalDef {
        id: id.into(),
        priority_class,
        urgency: 50,
        preference: 0,
        obligation: 0,
        expected_benefit: 50,
        estimated_cost: 0,
        risk: 0,
        desired_state: BTreeMap::from([(desired.to_string(), Value::Bool(true))]),
        min_commitment_ticks: 0,
        interruptible: true,
        need_trigger: None,
        eligibility: BTreeMap::from([(eligible.to_string(), Value::Bool(true))]),
        terms: Vec::new(),
    }
}

fn action(id: &str, cost: i64, caps: &[&str], pre: &[&str], eff: &str) -> AgentActionDef {
    AgentActionDef {
        id: id.into(),
        preconditions: pre.iter().map(|k| (k.to_string(), Value::Bool(true))).collect(),
        predicted_effects: BTreeMap::from([(eff.to_string(), Value::Bool(true))]),
        cost,
        duration_ticks: 1,
        required_capabilities: caps.iter().map(|c| c.to_string()).collect::<BTreeSet<_>>(),
        required_reservations: Vec::new(),
        interruptible: true,
        parameters: Vec::new(),
    }
}

/// The agency: the guards as actors bound to the world's individuals, the watch's goals (the vault's is the more
/// important) and the actions, which are the world's content actions by name.
fn watch_kernel(world: &World, guards: &[&str], policy: CollectiveFailurePolicy) -> AnimusKernel {
    let mut k = AnimusKernel::new(KernelConfig::new("animus:watch", 9));
    k.goals.push(goal("goal:secure_gate", 5, "gate.threat", "gate.secured"));
    k.goals.push(goal("goal:secure_vault", 10, "vault.threat", "vault.secured"));
    k.goals.push(goal("goal:rest", 9, "bed.calls", "bed.slept"));
    k.actions.extend([
        action("example:inspect_gate", 1, &["example:patrol"], &[], "gate.inspected"),
        action("example:bar_gate", 1, &["bar"], &["gate.inspected"], "gate.secured"),
        action("example:bar_gate_backup", 3, &["example:patrol"], &[], "gate.secured"),
        action("example:seal_vault", 1, &[], &["vault.threat"], "vault.secured"),
    ]);
    // What the world commits is perceived: the inspection the world committed (a public event) tells every guard the
    // gate is inspected, which the bar's precondition reads when its step is dispatched.
    k.perception_rules.push(animus::PerceptionRule {
        id: "example:saw_inspection".into(),
        event_type: "example:inspect_gate".into(),
        subject: animus::PerceptionSource::Literal(s("gate")),
        predicate: animus::PerceptionSource::Literal(s("inspected")),
        value: animus::PerceptionSource::Literal(true.into()),
        confidence: 1000,
        confidence_from: None,
        recipients: animus::PerceptionRecipients::Visible,
        expires_after: None,
        evidence_fields: Vec::new(),
    });
    let instance = Provider::describe(world).instance_id;
    for g in guards {
        let mut a = AgentRecord::new(g, "guard");
        a.capabilities.extend(["example:patrol".to_string(), "bar".to_string()]);
        let (ns, local) = g.split_once(':').unwrap();
        a.world_entity = Some(nexus::RecordRef::new(&instance, ns, local).unwrap());
        k.create_agent(a).unwrap();
    }
    k.start().unwrap();
    let mut watch = CollectiveAgent::new(WATCH);
    watch.members = guards.iter().map(|g| g.to_string()).collect();
    // The scope is the world's group: a step may go to a guard the world holds as the watch's member.
    watch.delegated_scopes.insert(WATCH.into());
    watch.assignment_scope = WATCH.into();
    watch.autonomous = true;
    watch.priority_class = 5;
    watch.failure_policy = policy;
    k.register_collective(watch).unwrap();
    k
}

/// The composition: EDICT in the world slot, ANIMUS in the agency slot; who decides for each guard registered in
/// NEXUS and with the world.
fn compose(world: &mut World, k: &AnimusKernel, deciders: &[(&str, &str)]) -> Composition {
    let agency = Provider::describe(k).instance_id;
    let slots = Slots { clock: "host:clock".into(), world: Some(Provider::describe(world).instance_id), agency: Some(agency), ..Slots::default() };
    let mut comp = Composition::new(SESSION, &slots, &[world, k]).unwrap();
    for (actor, controller) in deciders {
        comp.register_decision_controller(actor, controller).unwrap();
        let r = Provider::submit(world, &cmd(&format!("decides:{actor}"), "core:register_decision_provider", Value::map([("scope", s(actor)), ("provider", s(controller))]))).unwrap();
        assert_eq!(r.status, Status::Completed, "{r:?}");
    }
    comp
}

/// The host as the collective's sensor: the world's facts as the watch may read them, through the contract, told to
/// the watch. Returns what was read.
fn sense(world: &World, k: &mut AnimusKernel, observer: &Observer) -> Vec<Fact> {
    let provider: &dyn Provider = world;
    let page = provider.query_at(None, &SharedQuery::Facts { subject: None, predicate: Some("threat".into()) }.to_value(), observer).unwrap();
    let facts: Vec<Fact> = page.items.iter().map(|i| Fact::from_value(i).unwrap()).collect();
    for f in &facts {
        k.push_observation(Observation {
            recipient: WATCH.into(),
            subject: f.subject.clone(),
            predicate: f.predicate.clone(),
            value: f.value.clone(),
            tick: world.tick(),
            source: Provider::describe(world).instance_id,
            confidence: 1000,
            expiry_tick: None,
            evidence: Value::map([("revision", s(&f.revision)), ("authority", s(&f.authority))]),
        })
        .unwrap();
    }
    facts
}

/// One composition tick: the world's next (the world was stepped once by its setup).
fn step(comp: &mut Composition, world: &mut World, k: &mut AnimusKernel) -> TickReport {
    let tick = world.tick() + 1;
    comp.step_tick(world, Some(k), None, &Observer::unrestricted("host"), tick, 100).unwrap()
}

fn assignment(k: &AnimusKernel, id: &str) -> (String, String, AssignmentStatus) {
    let a = &k.assignments[id];
    (a.recipient_id.clone(), a.activity_def_id.clone(), a.status)
}

fn is(recipient: &str, activity: &str, status: AssignmentStatus) -> (String, String, AssignmentStatus) {
    (recipient.to_string(), activity.to_string(), status)
}

/// AN-01.T1, T2 and SYS-03 through the composition, with the configured response `reassign`.
///
/// - T1 "A collective selects a goal from permitted observations and produces a plan without a domain-specific
///   decision controller": the watch may read the gate's threat and not the vault's; told what it may read, it
///   chooses the gate (the vault's goal, more important, is not open to it) and plans with ANIMUS's own stages.
/// - T2 "A valid plan produces an assignment. A recipient can accept or decline it. A failure causes a configured
///   response or replanning": guard_a has business of its own and declines by its own goal; guard_b, decided for
///   by the host's chooser taking that stage, accepts, and the world refuses its action (the world denies guard_b
///   the inspection); the step is reassigned to guard_c, who accepts by its own policy and whose action the world
///   commits.
/// - SYS-03 "A collective delegates an objective. Independent recipients can respond according to their configured
///   authority and decision policy."
#[test]
fn an01_sys03_a_collective_delegates_over_edict_and_its_members_answer_by_their_own_authority() {
    const A: &str = "person:guard_a";
    const B: &str = "person:guard_b";
    const C: &str = "person:guard_c";
    let mut world = watch_world(&[(A, &[]), (B, &["example:inspect_gate"]), (C, &[])], 1);
    let mut k = watch_kernel(&world, &[A, B, C], CollectiveFailurePolicy::Reassign);
    let agency = Provider::describe(&k).instance_id;
    let mut comp = compose(&mut world, &k, &[(A, &agency), (B, &agency), (C, &agency)]);
    // One controller per actor (AUTH-005): a second claim on guard_b's decisions is refused, and the agency's stands.
    assert_eq!(comp.register_decision_controller(B, "host:other").unwrap_err().code, ErrorCode::DuplicateConflict);
    // guard_b's answer to an assignment is the host chooser's, a decision provider taking that stage in the agency
    // that holds guard_b's authority (addendum AN-A002): it accepts what it is asked. guard_a and guard_c answer by their own
    // policy: the kernel's reference rule, which puts its own answer first (decline when the actor has more
    // important business of its own), passed through unchanged. The host keeps who was asked what, and the answer.
    let asked: Rc<RefCell<Vec<(String, String, String)>>> = Rc::default();
    let seen = asked.clone();
    k.set_decision_point(move |req: &DecisionRequest| match req {
        DecisionRequest::Assignment { agent_id, assignment, candidates, .. } => {
            let pick = if agent_id == B { candidates.iter().position(|c| c == ASSIGNMENT_ACCEPT).unwrap() } else { 0 };
            seen.borrow_mut().push((agent_id.clone(), assignment.get("activity").and_then(Value::as_str).unwrap_or("").to_string(), candidates[pick].clone()));
            DecisionAnswer::Choose(pick)
        }
        other => other.default_answer(),
    });

    // T1: what the watch may read. The world gives the watch's observer the gate and not the vault.
    let watch_eye = Observer::scoped(WATCH, &["example:watch"]);
    let read = sense(&world, &mut k, &watch_eye);
    assert_eq!(read.iter().map(|f| f.subject.as_str()).collect::<Vec<_>>(), ["gate"], "the watch may read the gate's threat only");
    let all = Provider::query_at(&world, None, &SharedQuery::Facts { subject: None, predicate: Some("threat".into()) }.to_value(), &Observer::unrestricted("host")).unwrap();
    assert_eq!(all.items.len(), 2, "the vault's threat is in the world all the same");
    // guard_a's own business, of a higher class than the watch's assignments.
    k.push_observation(Observation { recipient: A.into(), subject: "bed".into(), predicate: "calls".into(), value: true.into(), tick: 0, source: "host".into(), confidence: 1000, expiry_tick: None, evidence: Value::Null }).unwrap();

    let asked_of = |n: usize| asked.borrow()[n].clone();
    let answer = |who: &str, what: &str, a: &str| (who.to_string(), what.to_string(), a.to_string());

    // First tick (B2): the watch decides on what it was told: the gate, not the vault, planned by the agency's own
    // stages. The first step goes to guard_a, who declines by its own goal; the configured response gives it to
    // guard_b, for whom the host's chooser accepts. guard_b's intent reaches the world under guard_b's reference
    // (B3); the world refuses it, as it denies guard_b the inspection; the refusal is the intent's outcome and the
    // assignment's failure (B4).
    let rep = step(&mut comp, &mut world, &mut k);
    let watch = &k.collectives[WATCH];
    assert_eq!(watch.active_goal.as_deref(), Some("goal:secure_gate"), "chosen from what it may read");
    assert_eq!(watch.shared_plan_steps, vec!["example:inspect_gate", "example:bar_gate"], "planned by the agency's own stages");
    assert_eq!(k.beliefs[WATCH].get("vault", "threat"), &Value::Unknown, "nothing it may not read reached it");
    assert_eq!(assignment(&k, "assignment.0"), is(A, "example:inspect_gate", AssignmentStatus::Declined));
    assert_eq!(asked_of(0), answer(A, "example:inspect_gate", ASSIGNMENT_DECLINE), "guard_a's own policy declined");
    assert_eq!(asked_of(1), answer(B, "example:inspect_gate", ASSIGNMENT_ACCEPT), "guard_b's answer was the host chooser's");
    assert_eq!(assignment(&k, "assignment.1"), is(B, "example:inspect_gate", AssignmentStatus::Failed));
    let intent_b = k.intents.values().find(|i| i.agent_id == B).expect("guard_b's step is its own intent").clone();
    assert_eq!((intent_b.action_type.as_str(), intent_b.status), ("example:inspect_gate", IntentStatus::Failed));
    let sent = world.command_log().iter().find(|i| i.action_type == "example:inspect_gate").cloned().expect("the composition submitted it");
    assert_eq!(sent.actor_ref.as_deref(), Some(B));
    let refused = rep.final_receipts.iter().find(|r| r.operation_id == sent.operation_id).cloned().expect("the world's answer reached the agency at B4");
    assert_eq!((refused.status, refused.code), (Status::Failed, Some(ErrorCode::NotAuthorised)), "{refused:?}");
    assert!(refused.message.contains("denied"), "{}", refused.message);
    assert!(!world.events().iter().any(|e| e.event_type == "example:inspect_gate"), "nothing was committed for the refused action");

    // Second tick: the configured response gives the step to the member who neither declined nor failed it; guard_c
    // accepts by its own policy and the world commits its inspection.
    let rep = step(&mut comp, &mut world, &mut k);
    assert_eq!(asked_of(2), answer(C, "example:inspect_gate", ASSIGNMENT_ACCEPT), "guard_c accepted by its own policy");
    assert_eq!(assignment(&k, "assignment.2"), is(C, "example:inspect_gate", AssignmentStatus::Fulfilled));
    assert!(rep.final_receipts.iter().any(|r| r.status == Status::Completed && k.intents.get(&r.operation_id).map_or(false, |i| i.agent_id == C)));
    let inspected: Vec<_> = world.events().iter().filter(|e| e.event_type == "example:inspect_gate").collect();
    assert_eq!(inspected.len(), 1);
    assert_eq!(inspected[0].actor_id.as_deref(), Some(C));

    // Third and fourth ticks: the bar, the same way: guard_a declines it, guard_b's chooser accepts, and the world
    // commits it, spending the store's plank. Every step of the delegated plan is done.
    step(&mut comp, &mut world, &mut k);
    assert_eq!(assignment(&k, "assignment.3"), is(A, "example:bar_gate", AssignmentStatus::Declined));
    step(&mut comp, &mut world, &mut k);
    assert_eq!(asked_of(4), answer(B, "example:bar_gate", ASSIGNMENT_ACCEPT));
    assert_eq!(assignment(&k, "assignment.4"), is(B, "example:bar_gate", AssignmentStatus::Fulfilled));
    assert_eq!(world.state().accounts["acct:gate_store"].balance("example:plank"), 0, "the world spent the plank, once");
    assert!(k.collectives[WATCH].shared_plan.iter().all(|t| t.status == AssignmentStatus::Fulfilled), "{:?}", k.collectives[WATCH].shared_plan);
    assert!(!k.intents.values().any(|i| i.agent_id == A), "guard_a, who declined, was made to do nothing");

    // The world says the gate is no longer threatened; the host tells the watch what it may read; nothing more is
    // delegated.
    submit_ok(&mut world, cmd("host:calm", "core:update_fact", Value::map([("fact", s("fact:gate")), ("value", false.into())])));
    step(&mut comp, &mut world, &mut k);
    sense(&world, &mut k, &watch_eye);
    let assigned = k.assignments.len();
    for _ in 0..3 {
        step(&mut comp, &mut world, &mut k);
    }
    assert_eq!(k.beliefs[WATCH].get("gate", "threat"), &Value::Bool(false));
    assert_eq!(k.assignments.len(), assigned, "nothing more is delegated once the threat is gone");
    assert_eq!(world.events().iter().filter(|e| e.event_type == "example:bar_gate" || e.event_type == "resource.consumed").count(), 1, "barred once");
    world.check_invariants().unwrap();
}

/// AN-01.T2 "A failure causes a configured response or replanning", the other response: with `replan`, the world's
/// refusal of a step (the gate store has no plank to bar the gate with) makes the watch plan again around it, and
/// the new plan's step is assigned, accepted and committed by the world.
#[test]
fn an01_a_step_the_world_refuses_makes_the_collective_replan() {
    const A: &str = "person:guard_a";
    const B: &str = "person:guard_b";
    let mut world = watch_world(&[(A, &[]), (B, &[])], 0);
    let mut k = watch_kernel(&world, &[A, B], CollectiveFailurePolicy::Replan);
    let agency = Provider::describe(&k).instance_id;
    let mut comp = compose(&mut world, &k, &[(A, &agency), (B, &agency)]);
    sense(&world, &mut k, &Observer::scoped(WATCH, &["example:watch"]));
    for _ in 1..=10 {
        step(&mut comp, &mut world, &mut k);
        if k.collectives[WATCH].shared_plan_steps == vec!["example:bar_gate_backup"] && k.collectives[WATCH].shared_plan.iter().all(|s| s.status == AssignmentStatus::Fulfilled) {
            break;
        }
    }
    let bar = world.command_log().iter().find(|i| i.action_type == "example:bar_gate").cloned().expect("example:bar_gate reached the world");
    let r = world.command_status(&bar.operation_id).unwrap();
    assert_eq!(r.status, Status::Failed, "no plank in the store: {r:?}");
    let failed: Vec<_> = k.assignments.values().filter(|a| a.activity_def_id == "example:bar_gate").collect();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].status, AssignmentStatus::Failed, "the world's refusal is the assignment's failure");
    assert_eq!(k.collectives[WATCH].shared_plan_steps, vec!["example:bar_gate_backup"], "the watch planned again around the refused step");
    let backup: Vec<_> = world.events().iter().filter(|e| e.event_type == "example:bar_gate_backup").collect();
    assert_eq!(backup.len(), 1, "the new plan's step was committed by the world, once");
    assert!(k.collectives[WATCH].shared_plan.iter().all(|s| s.status == AssignmentStatus::Fulfilled));
    assert_eq!(world.state().accounts["acct:gate_store"].balance("example:plank"), 0);
    world.check_invariants().unwrap();
}

// ================================================================================================================ AN-07

/// EDICT shared between the kernel's provider (the contract) and its reservation contract: one world, two of its
/// contracts, as NEXUS 13 keeps them apart. The host keeps a handle to step it and to carry out what the kernel
/// dispatches.
#[derive(Clone)]
struct Shared(Rc<RefCell<World>>);

impl Provider for Shared {
    fn describe(&self) -> nexus::ServiceDescriptor {
        Provider::describe(&*self.0.borrow())
    }
    fn get_frontier(&self, scope: &str) -> nexus::Result<nexus::Frontier> {
        Provider::get_frontier(&*self.0.borrow(), scope)
    }
    fn query_at(&self, frontier: Option<&nexus::Frontier>, query: &Value, observer: &Observer) -> nexus::Result<nexus::provider::ProjectionPage> {
        Provider::query_at(&*self.0.borrow(), frontier, query, observer)
    }
    fn read_events(&self, scope: &str, after: nexus::Cursor, through: Option<nexus::Cursor>, filter: &nexus::EventFilter, observer: &Observer, limit: usize) -> nexus::Result<nexus::provider::EventPage> {
        Provider::read_events(&*self.0.borrow(), scope, after, through, filter, observer, limit)
    }
    fn validate(&self, intent: &Intent) -> nexus::Result<nexus::provider::ValidationResult> {
        Provider::validate(&*self.0.borrow(), intent)
    }
    fn submit(&mut self, intent: &Intent) -> nexus::Result<Receipt> {
        Provider::submit(&mut *self.0.borrow_mut(), intent)
    }
    fn status(&self, operation_id: &str) -> nexus::Result<Receipt> {
        Provider::status(&*self.0.borrow(), operation_id)
    }
    fn cancel(&mut self, operation_id: &str, reason: &str) -> nexus::Result<Receipt> {
        Provider::cancel(&mut *self.0.borrow_mut(), operation_id, reason)
    }
}

impl nexus::ReservationProvider for Shared {
    fn acquire_reservation(&mut self, req: nexus::Reservation) -> nexus::Result<Receipt> {
        nexus::ReservationProvider::acquire_reservation(&mut *self.0.borrow_mut(), req)
    }
    fn release_reservation(&mut self, reservation_id: &str, lease_epoch: u64) -> nexus::Result<Receipt> {
        nexus::ReservationProvider::release_reservation(&mut *self.0.borrow_mut(), reservation_id, lease_epoch)
    }
}

const SELLER: &str = "person:seller";
const BUYER: &str = "person:buyer";

/// The market: a seller with 10 grain and a buyer with `coin`, each with an account the world knows by the actor's
/// id (EDICT reserves in the account of the reservation's owner), and the trade as a world action: grain from the
/// proposer to the counterparty and the price back, in one transaction.
fn market_world(coin: i64) -> World {
    let mut content = Content::new();
    for r in ["example:grain", "example:coin"] {
        let mut def = ResourceDef::new(r).unwrap();
        def.conserved = true;
        content.add_resource_def(def).unwrap();
    }
    content
        .add_action(
            &nexus::json::parse(
                r#"{"id":"example:trade","command":"core:transfer",
                    "parameters":{"from":{"event_field":"actor_id"},"to":{"event_field":"counterparty"},"resource":{"lit":"example:grain"},"quantity":{"event_field":"terms.quantity"}},
                    "effects":[{"type":"core:transfer","args":{"from":{"event_field":"counterparty"},"to":{"event_field":"actor_id"},"resource":{"lit":"example:coin"},"quantity":{"event_field":"terms.price"}}}]}"#,
            )
            .unwrap(),
        )
        .unwrap();
    let mut w = World::create(WorldConfig::new("market", 3), content).unwrap();
    for p in [SELLER, BUYER, "person:bystander"] {
        submit_ok(&mut w, cmd(&format!("setup:{p}"), "core:create_individual", Value::map([("id", s(p)), ("display_name", s(p))])));
        submit_ok(&mut w, cmd(&format!("setup:acct:{p}"), "core:create_account", Value::map([("id", s(p)), ("owner", s(p))])));
    }
    submit_ok(&mut w, cmd("setup:grain", "core:produce", Value::map([("account", s(SELLER)), ("resource", s("example:grain")), ("quantity", 10.into())])));
    if coin > 0 {
        submit_ok(&mut w, cmd("setup:coin", "core:produce", Value::map([("account", s(BUYER)), ("resource", s("example:coin")), ("quantity", coin.into())])));
    }
    w.step().unwrap();
    w
}

/// The traders: a seller who takes no less than `floor`, a buyer who pays no more than `ceiling`, and the world as
/// the kernel's provider with its reservation contract.
fn traders(world: &Shared, floor: i64, ceiling: i64) -> AnimusKernel {
    let mut k = AnimusKernel::new(KernelConfig::new("animus:market", 7));
    k.start().unwrap();
    let mut seller = AgentRecord::new(SELLER, "trader");
    seller.capabilities.insert("trade".into());
    seller.preferences.insert("offer.price.min".into(), floor);
    let mut buyer = AgentRecord::new(BUYER, "trader");
    buyer.capabilities.insert("trade".into());
    buyer.preferences.insert("offer.price.max".into(), ceiling);
    k.create_agent(seller).unwrap();
    k.create_agent(buyer).unwrap();
    k.create_agent(AgentRecord::new("person:bystander", "trader")).unwrap();
    let reservations: Rc<RefCell<dyn nexus::ReservationProvider>> = Rc::new(RefCell::new(world.clone()));
    let provider = NexusWorld::new(Box::new(world.clone()), Observer::unrestricted("animus:market")).with_reservations(reservations);
    k.register_provider(Box::new(provider)).unwrap();
    k
}

fn terms(price: i64) -> Value {
    Value::map([("price", price.into()), ("quantity", 5.into()), ("item", s("grain"))])
}

fn message(k: &AnimusKernel, id: &str, agent: &str, kind: &str, parameters: Value) -> ActionIntent {
    ActionIntent {
        intent_id: id.into(),
        agent_id: agent.into(),
        action_type: kind.into(),
        parameters,
        requested_tick: k.tick(),
        deadline_tick: None,
        expected_revisions: BTreeMap::new(),
        idempotency_key: format!("an07/{id}"),
        execution_epoch: 1,
        status: IntentStatus::Proposed,
        executor_id: animus::DEFAULT_EXECUTOR.into(),
        progress: 0,
        reservations: Vec::new(),
    }
}

/// The seller's offer of 5 grain at `price`, held against one grain of its own in the world while it is open, and
/// committed by the world's `example:trade`.
fn offer(k: &mut AnimusKernel, id: &str, price: i64, extra: &[(&str, Value)]) {
    let mut p = BTreeMap::from([
        (negotiation::COUNTERPARTY.to_string(), s(BUYER)),
        (negotiation::TERMS.to_string(), terms(price)),
        (negotiation::COMMIT_ACTION.to_string(), s("example:trade")),
        (negotiation::RESERVATIONS.to_string(), Value::List(vec![s("example:grain")])),
    ]);
    p.extend(extra.iter().map(|(k, v)| (k.to_string(), v.clone())));
    let m = message(k, id, SELLER, negotiation::PROPOSE, Value::Map(p));
    k.submit_intent(m).unwrap();
}

/// One round: the kernel's tick, then the world's (which commits what the kernel reserved or released).
fn round(k: &mut AnimusKernel, w: &Shared) {
    let next = k.tick() + 1;
    k.step(next, 100).unwrap();
    w.0.borrow_mut().step().unwrap();
}

/// The host as the executor: carries the kernel's dispatched world action to the world under the actor's reference,
/// runs the world's tick, and reports the world's answer back as the outcome. Returns the intent and the receipt.
fn carry_out(k: &mut AnimusKernel, w: &Shared) -> (ActionIntent, Receipt) {
    let mut taken = k.take_dispatched();
    assert_eq!(taken.len(), 1, "one world action: {taken:?}");
    let i = taken.remove(0);
    let intent = Intent { operation_id: i.intent_id.clone(), issuer_id: "host:executor".into(), actor_ref: Some(i.agent_id.clone()), action_type: i.action_type.clone(), schema_version: 1, effective_tick: None, expected_revisions: Default::default(), execution_epoch: None, parameters: i.parameters.clone() };
    let queued = Provider::submit(&mut *w.0.borrow_mut(), &intent).unwrap();
    assert_eq!(queued.status, Status::Queued, "{queued:?}");
    w.0.borrow_mut().step().unwrap();
    let r = Provider::status(&*w.0.borrow(), &i.intent_id).unwrap();
    let status = if r.status == Status::Completed { IntentStatus::Committed } else { IntentStatus::Failed };
    let reason = r.code.map(|c| format!("{c:?}")).unwrap_or_else(|| "COMMITTED".into());
    let now = w.0.borrow().tick();
    let applied = k.apply_outcome(ActionOutcome { intent_id: i.intent_id.clone(), outcome_id: format!("outcome:{}", i.intent_id), status, completion_tick: now, effects: Value::Null, event_refs: r.event_refs.clone(), reason_code: reason }).unwrap();
    assert!(applied);
    (i, r)
}

fn status(k: &AnimusKernel, p: &str) -> ProposalStatus {
    k.negotiations.proposals[p].status
}

fn bal(w: &Shared, acct: &str, r: &str) -> (i64, i64) {
    let w = w.0.borrow();
    let a = &w.state().accounts[acct];
    (a.balance(r), a.balance(r) - a.available(r))
}

/// AN-07.T1 "Two subjects with different preferences can propose, reject, revise and accept an offer." and T2's
/// second sentence "No commitment becomes effective without the required authorization", with EDICT as the world:
/// the seller asks 100 and takes no less than 60, the buyer pays no more than 80; the buyer revises to 80 and the
/// seller accepts. While the proposal is open, its reservation is EDICT's (one grain held in the seller's account).
/// Both parties' acceptance is not yet a commitment: the commitment is the world's `example:trade`, which EDICT
/// commits in one transaction (grain one way, coin the other) and then the reservation is released at EDICT. The
/// commitment cites the world's events.
#[test]
fn an07_t1_t2_two_traders_negotiate_and_the_world_commits_the_accepted_trade_atomically() {
    let w = Shared(Rc::new(RefCell::new(market_world(200))));
    let mut k = traders(&w, 60, 80);
    offer(&mut k, "offer:1", 100, &[]);
    round(&mut k, &w);
    assert_eq!(status(&k, "proposal.1"), ProposalStatus::Proposed);
    assert_eq!(bal(&w, SELLER, "example:grain"), (10, 1), "the proposal's reservation is held by the world");
    let held = k.reservations_on("example:grain");
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].provider.as_deref(), Some(Provider::describe(&*w.0.borrow()).instance_id.as_str()), "asked of the world, not the kernel's own capacities");

    round(&mut k, &w);
    assert_eq!((status(&k, "proposal.1"), k.negotiations.proposals["proposal.1"].terms.clone()), (ProposalStatus::Countered, terms(80)), "the buyer revised");
    round(&mut k, &w);
    assert_eq!(status(&k, "proposal.1"), ProposalStatus::Accepted, "both parties authorised the same terms");
    assert!(k.negotiations.commitments.is_empty(), "and nothing is committed until the world confirms");
    assert_eq!(bal(&w, SELLER, "example:grain"), (10, 1), "the grain is still held");

    let (i, r) = carry_out(&mut k, &w);
    assert_eq!((i.agent_id.as_str(), i.action_type.as_str()), (SELLER, "example:trade"));
    assert_eq!(r.status, Status::Completed, "{r:?}");
    assert_eq!(status(&k, "proposal.1"), ProposalStatus::Committed);
    let c = k.negotiations.commitments.values().next().unwrap().clone();
    assert_eq!(c.get("terms"), Some(&terms(80)));
    assert_eq!(c.get("event_refs"), Some(&Value::List(r.event_refs.iter().map(|e| s(e)).collect())), "the commitment cites what the world committed");
    // Committed in one transaction: both legs.
    assert_eq!((bal(&w, SELLER, "example:grain").0, bal(&w, BUYER, "example:grain").0), (5, 5));
    assert_eq!((bal(&w, SELLER, "example:coin").0, bal(&w, BUYER, "example:coin").0), (80, 120));
    // The reservation goes back at the world.
    w.0.borrow_mut().step().unwrap();
    assert!(k.reservations_on("example:grain").is_empty());
    assert_eq!(bal(&w, SELLER, "example:grain"), (5, 0), "released at the world");
    w.0.borrow().check_invariants().unwrap();
}

/// AN-07.T2 "Rejection and expiry release applicable reservations. No commitment becomes effective without the
/// required authorization.", each held at EDICT:
/// - rejection (preferences that never meet, one revision allowed) releases the grain the world held;
/// - expiry (nobody answers by the proposal's tick) releases it, and an acceptance after it commits nothing;
/// - both parties accept, and the world refuses the trade (the buyer has 50 coin for a price of 70): no commitment,
///   neither leg moved, the reservation released;
/// - an offer that names no world action, with a world present, is not committed by the parties' word alone.
#[test]
fn an07_t2_rejection_expiry_and_the_world_s_refusal_release_edict_reservations_and_commit_nothing() {
    // Rejection.
    let w = Shared(Rc::new(RefCell::new(market_world(200))));
    let mut k = traders(&w, 90, 80);
    offer(&mut k, "offer:1", 100, &[(negotiation::MAX_REVISIONS, 1.into())]);
    round(&mut k, &w);
    assert_eq!(bal(&w, SELLER, "example:grain"), (10, 1));
    for _ in 0..3 {
        round(&mut k, &w);
    }
    assert_eq!(status(&k, "proposal.1"), ProposalStatus::Rejected);
    assert!(k.reservations_on("example:grain").is_empty());
    assert_eq!(bal(&w, SELLER, "example:grain"), (10, 0), "rejection released the world's reservation");
    assert!(k.negotiations.commitments.is_empty());

    // Expiry.
    let w = Shared(Rc::new(RefCell::new(market_world(200))));
    let mut k = traders(&w, 60, 80);
    k.set_decision_point(|req: &DecisionRequest| match req {
        DecisionRequest::Proposal { .. } => DecisionAnswer::Decline,
        other => other.default_answer(),
    });
    offer(&mut k, "offer:1", 100, &[(negotiation::EXPIRES_TICK, 3.into())]);
    round(&mut k, &w);
    round(&mut k, &w);
    assert_eq!((status(&k, "proposal.1"), bal(&w, SELLER, "example:grain")), (ProposalStatus::Proposed, (10, 0)));
    round(&mut k, &w);
    assert_eq!(status(&k, "proposal.1"), ProposalStatus::Expired);
    assert_eq!(bal(&w, SELLER, "example:grain"), (10, 0), "expiry released the world's reservation");
    let late = message(&k, "late:1", BUYER, negotiation::ACCEPT, Value::map([(negotiation::PROPOSAL_ID, s("proposal.1")), (negotiation::REVISION, 1.into())]));
    k.submit_intent(late).unwrap();
    round(&mut k, &w);
    assert_eq!(k.intents["late:1"].status, IntentStatus::Rejected);
    assert!(k.negotiations.commitments.is_empty() && k.take_dispatched().is_empty());

    // The world refuses the trade both parties accepted.
    let w = Shared(Rc::new(RefCell::new(market_world(50))));
    let mut k = traders(&w, 60, 80);
    offer(&mut k, "offer:1", 70, &[]);
    round(&mut k, &w);
    round(&mut k, &w);
    assert_eq!(status(&k, "proposal.1"), ProposalStatus::Accepted);
    let before = (bal(&w, SELLER, "example:grain").0, bal(&w, BUYER, "example:grain").0, bal(&w, BUYER, "example:coin").0);
    let (_, r) = carry_out(&mut k, &w);
    assert_eq!(r.status, Status::Failed, "{r:?}");
    assert_eq!(status(&k, "proposal.1"), ProposalStatus::Rejected);
    assert!(k.negotiations.commitments.is_empty(), "the world refused: there is no commitment");
    assert_eq!((bal(&w, SELLER, "example:grain").0, bal(&w, BUYER, "example:grain").0, bal(&w, BUYER, "example:coin").0), before, "neither leg moved");
    w.0.borrow_mut().step().unwrap();
    assert_eq!(bal(&w, SELLER, "example:grain"), (10, 0), "and the reservation was released at the world");

    // No world action named: the parties' word is not a commitment while a world is present.
    let w = Shared(Rc::new(RefCell::new(market_world(200))));
    let mut k = traders(&w, 60, 80);
    let m = message(&k, "offer:bare", SELLER, negotiation::PROPOSE, Value::map([(negotiation::COUNTERPARTY, s(BUYER)), (negotiation::TERMS, terms(70))]));
    k.submit_intent(m).unwrap();
    for _ in 0..3 {
        round(&mut k, &w);
    }
    assert_eq!(status(&k, "proposal.1"), ProposalStatus::Rejected);
    assert!(k.negotiations.commitments.is_empty());
    assert_eq!(bal(&w, BUYER, "example:grain").0, 0);
    w.0.borrow().check_invariants().unwrap();
}

/// AN-07.T3 "Duplicate or delayed messages do not produce duplicate commitments. The exchange survives checkpoint
/// and restore.", with EDICT as the world: the exchange is saved mid-way (ANIMUS's snapshot and EDICT's checkpoint,
/// the reservation open in both) and restored into a fresh kernel and world, which go on to the same end as the
/// uninterrupted pair; the acceptance sent twice, the world's trade carried out twice under its id and its outcome
/// reported twice give one trade at the world and one commitment.
#[test]
fn an07_t3_duplicates_commit_once_and_the_exchange_survives_checkpoint_and_restore() {
    let run = |restore_at: Option<u32>| {
        let mut w = Shared(Rc::new(RefCell::new(market_world(200))));
        let mut k = traders(&w, 60, 80);
        offer(&mut k, "offer:1", 100, &[]);
        for n in 0..3 {
            if restore_at == Some(n) {
                let snapshot = k.export_snapshot();
                let checkpoint = w.0.borrow().export_checkpoint();
                let (cfg, content) = (w.0.borrow().config().clone(), w.0.borrow().content().clone());
                let restored_world = World::restore(cfg, content, &checkpoint).unwrap();
                assert_eq!(restored_world.state_hash(), w.0.borrow().state_hash());
                w = Shared(Rc::new(RefCell::new(restored_world)));
                let mut fresh = AnimusKernel::new(KernelConfig::new("animus:market", 7));
                let reservations: Rc<RefCell<dyn nexus::ReservationProvider>> = Rc::new(RefCell::new(w.clone()));
                fresh.register_provider(Box::new(NexusWorld::new(Box::new(w.clone()), Observer::unrestricted("animus:market")).with_reservations(reservations))).unwrap();
                fresh.start().unwrap();
                fresh.restore_snapshot(&snapshot).unwrap();
                assert_eq!(fresh.state_hash(), k.state_hash(), "restored whole");
                assert_eq!(fresh.negotiations, k.negotiations, "the exchange as it was, its reservation with it");
                assert_eq!(bal(&w, SELLER, "example:grain"), (10, 1), "the restored world holds the open proposal's reservation");
                assert_eq!(fresh.reservations_on("example:grain").len(), 1);
                k = fresh;
            }
            round(&mut k, &w);
        }
        assert_eq!(status(&k, "proposal.1"), ProposalStatus::Accepted);
        // A duplicate acceptance (the seller's accept again, delayed): nothing more.
        let again = message(&k, "accept:again", SELLER, negotiation::ACCEPT, Value::map([(negotiation::PROPOSAL_ID, s("proposal.1")), (negotiation::REVISION, 2.into())]));
        k.submit_intent(again).unwrap();
        let (i, r) = carry_out(&mut k, &w);
        assert_eq!(r.status, Status::Completed);
        // The executor delivers the world action again under its id: the world answers from its receipt.
        let dup = Intent { operation_id: i.intent_id.clone(), issuer_id: "host:executor".into(), actor_ref: Some(i.agent_id.clone()), action_type: i.action_type.clone(), schema_version: 1, effective_tick: None, expected_revisions: Default::default(), execution_epoch: None, parameters: i.parameters.clone() };
        let replay = Provider::submit(&mut *w.0.borrow_mut(), &dup).unwrap();
        assert_eq!(replay.status, Status::Completed, "answered from its receipt");
        // And the outcome reported twice.
        let second = k.apply_outcome(ActionOutcome { intent_id: i.intent_id.clone(), outcome_id: format!("outcome:{}", i.intent_id), status: IntentStatus::Committed, completion_tick: 9, effects: Value::Null, event_refs: r.event_refs.clone(), reason_code: "COMMITTED".into() }).unwrap();
        assert!(!second, "a second outcome for a closed intent changes nothing");
        round(&mut k, &w);
        round(&mut k, &w);
        assert_ne!(k.intents["accept:again"].status, IntentStatus::Committed, "a delayed duplicate acceptance commits nothing");
        assert_eq!(k.negotiations.commitments.len(), 1, "one commitment");
        let trades = w.0.borrow().events().iter().filter(|e| e.event_type == "resource.transferred" && e.payload.get("resource") == Some(&s("example:grain"))).count();
        assert_eq!(trades, 1, "one trade at the world");
        assert_eq!((bal(&w, SELLER, "example:grain"), bal(&w, BUYER, "example:coin").0), ((5, 0), 120));
        w.0.borrow().check_invariants().unwrap();
        let world_hash = w.0.borrow().state_hash();
        (k.state_hash(), world_hash)
    };
    let uninterrupted = run(None);
    for at in [1, 2] {
        assert_eq!(run(Some(at)), uninterrupted, "restored before round {at}: the same end as the uninterrupted exchange");
    }
}
