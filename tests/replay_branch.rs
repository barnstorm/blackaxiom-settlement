//! A recorded run of the three engines replayed into an EDICT branch (NEXUS §19, I-18; BA-CAR-001 settlement-1).
//!
//! The run is the contract-only composition: EDICT fills the world slot, ANIMUS the agency slot and OMEN the
//! narrative slot, and `nexus::Composition` records every tick (`step_tick_recorded`). The replay takes the record
//! alone and an EDICT `branch_clone` of the world as it was where the record began: the agency's and the
//! narrative's answers are the record's (the simulated host results), nothing live is asked, and the world the
//! branch was taken from is not touched. A replay given something other than what the original had stops at the
//! first divergence and names it.
//!
//! The names are the shared ones (rule 2): the actor's action is the world's content action of the same id, and the
//! relief development is `tests/common`'s.

use animus::kernel::{AnimusKernel, KernelConfig};
use animus::motivation::{AgentActionDef, GoalDef};
use animus::types::AgentRecord;
use edict::{Content, World, WorldConfig};
use nexus::record::{RecordedAnswer, RecordedIntent, RunEntry, RunRecord, StepOutcome};
use nexus::{json, Composition, Intent, NarrativeRunner, Observer, Provider, Slots, Status, TickReport, Value};
use omen::schema::ContentPack;
use omen::{DomainConfig, InstanceStatus, OmenDomain};
use oracle::algorithms::GoapState;
use std::collections::{BTreeMap, BTreeSet};

mod common;

const SESSION: &str = "settlement:replay";
const ACTOR: &str = "person:1";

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

/// What the world is, as far as a replay can tell: its tick, revision, state and journal hashes, events, random
/// streams, receipts, command log and next id.
type Fingerprint = (i64, String, String, String, usize, Vec<(String, u64, u64)>, usize, usize, u64);

fn fingerprint(w: &World) -> Fingerprint {
    let streams = w.state().rng.iter().map(|(k, r)| (k.clone(), r.state, r.draws)).collect();
    (w.tick(), w.revision(), w.state_hash(), w.journal_hash(), w.events().len(), streams, w.state().receipts.len(), w.command_log().len(), w.state().next_id)
}

/// The pantry: one hungry person with five rations, and eating as the world's action (two rations). A shortage is
/// already queued for tick 3 by the host: an input the world holds where the record begins.
fn pantry() -> World {
    let mut content = Content::new();
    content.add_resource("example:food").unwrap();
    content
        .add_action(&json::parse(r#"{"id":"example:eat","command":"core:consume","parameters":{"account":{"lit":"acct:person:1"},"resource":{"lit":"example:food"},"quantity":{"lit":2}}}"#).unwrap())
        .unwrap();
    let mut world = World::create(WorldConfig::new("replay", 1), content).unwrap();
    for i in [
        cmd("setup:person", "core:create_individual", Value::map([("id", s(ACTOR)), ("display_name", s(ACTOR))])),
        cmd("setup:account", "core:create_account", Value::map([("id", s("acct:person:1")), ("owner", s(ACTOR))])),
        cmd("setup:food", "core:produce", Value::map([("account", s("acct:person:1")), ("resource", s("example:food")), ("quantity", 5.into())])),
    ] {
        world.submit_command(&i).unwrap();
    }
    world.step().unwrap();
    let mut shortage = cmd("host:shortage", "core:emit", Value::map([("event_type", s("example:shortage"))]));
    shortage.effective_tick = Some(3);
    assert_eq!(world.submit_command(&shortage).unwrap().status, Status::Queued);
    world
}

/// The agency: the person wants to be fed and can eat.
fn hungry() -> AnimusKernel {
    let mut k = AnimusKernel::new(KernelConfig::new("animus:replay", 1));
    k.goals = vec![GoalDef {
        id: "example:fed".into(),
        priority_class: 1,
        urgency: 500,
        preference: 0,
        obligation: 0,
        expected_benefit: 0,
        estimated_cost: 0,
        risk: 0,
        desired_state: GoapState::from([("agent.fed".to_string(), true.into())]),
        min_commitment_ticks: 1,
        interruptible: true,
        need_trigger: None,
        eligibility: GoapState::new(),
        terms: vec![],
    }];
    k.actions = vec![AgentActionDef {
        id: "example:eat".into(),
        preconditions: GoapState::new(),
        predicted_effects: GoapState::from([("agent.fed".to_string(), true.into())]),
        cost: 1,
        duration_ticks: 1,
        required_capabilities: BTreeSet::new(),
        required_reservations: vec![],
        interruptible: true,
        parameters: vec![],
    }];
    k.create_agent(AgentRecord::new(ACTOR, "default")).unwrap();
    k.start().unwrap();
    k
}

/// The narrative: the relief development, started before the run.
fn relief_domain(world: &World) -> OmenDomain {
    let mut pack = ContentPack::new("example:relief_pack", "1");
    pack.add_graph(common::relief("example:relief", None));
    let described = Provider::describe(world);
    OmenDomain::create_domain(DomainConfig::new("replay", &described.instance_id, 1), pack, &described.capabilities).unwrap()
}

fn slots(world: &World, k: &AnimusKernel, dom: &OmenDomain) -> Slots {
    Slots {
        clock: "host:clock".into(),
        world: Some(Provider::describe(world).instance_id),
        agency: Some(Provider::describe(k).instance_id),
        narrative: Some(Provider::describe(dom).instance_id),
        ..Slots::default()
    }
}

/// The content versions the host pins: the world's and the narrative's.
fn versions(world: &World) -> BTreeMap<String, String> {
    BTreeMap::from([(Provider::describe(world).instance_id, "example:pantry:1".to_string()), ("omen:replay".to_string(), "example:relief_pack:1".to_string())])
}

fn random_state() -> Value {
    Value::map([("edict_seed", 1.into())])
}

/// What a recorded run left behind.
struct Run {
    /// The world as it was where the record began: the source every replay branches from.
    start: World,
    world: World,
    kernel: AnimusKernel,
    dom: OmenDomain,
    /// OMEN's checkpoint where the record began.
    dom_start: Value,
    slots: Slots,
    record: RunRecord,
    reports: Vec<TickReport>,
}

/// Ticks 2 to 5, recorded: the person eats at ticks 2 and 3 (ANIMUS decides, EDICT commits) and the world refuses a
/// third meal at tick 4 (one ration left), the shortage the host queued is
/// committed, OMEN's relief development asks the world for the relief, and the world sends it.
fn recorded_run() -> Run {
    let mut world = pantry();
    let mut kernel = hungry();
    let mut dom = relief_domain(&world);
    let relief = dom.instantiate_graph("example:relief", BTreeMap::new(), "start:relief").unwrap();
    let slots = slots(&world, &kernel, &dom);
    let mut comp = Composition::new(SESSION, &slots, &[&world]).unwrap();
    // Who decides for the person, registered in NEXUS (AUTH-005) and with the world.
    let agency = Provider::describe(&kernel).instance_id;
    comp.register_decision_controller(ACTOR, &agency).unwrap();
    let r = Provider::submit(&mut world, &cmd("decides:person:1", "core:register_decision_provider", Value::map([("scope", s(ACTOR)), ("provider", s(&agency))]))).unwrap();
    assert_eq!(r.status, Status::Completed, "{r:?}");

    let start = world.branch_clone();
    let dom_start = dom.export_checkpoint();
    let mut record = comp.begin_run(&world, versions(&world), random_state()).unwrap();
    let obs = Observer::unrestricted("host");
    let mut reports = Vec::new();
    for tick in 2..=5 {
        reports.push(comp.step_tick_recorded(None, &mut world, Some(&mut kernel), Some(&mut dom), &obs, tick, 100, &mut record).unwrap());
    }

    // What happened, as the engines hold it.
    let ate: Vec<(i64, Option<&str>)> = world.events().iter().filter(|e| e.event_type == "resource.consumed").map(|e| (e.tick, e.actor_id.as_deref())).collect();
    assert_eq!(ate, vec![(2, Some(ACTOR)), (3, Some(ACTOR))], "the person ate at ticks 2 and 3, by the agency's decisions");
    assert_eq!(world.state().accounts["acct:person:1"].balance("example:food"), 1);
    let shortage = world.events().iter().find(|e| e.event_type == "example:shortage").unwrap();
    let sent = world.events().iter().find(|e| e.event_type == "example:relief_sent").expect("the relief was sent");
    assert_eq!((shortage.tick, sent.tick), (3, 4), "F5: asked at tick 3's B6, committed at tick 4");
    assert_eq!(dom.instances[&relief].status, InstanceStatus::Resolved);
    world.check_invariants().unwrap();
    dom.check_invariants().unwrap();
    Run { start, world, kernel, dom, dom_start, slots, record, reports }
}

fn replay(run: &Run, record: &RunRecord, branch: &mut World, narrative: Option<&mut dyn NarrativeRunner>) -> nexus::Result<Result<Vec<TickReport>, nexus::record::Divergence>> {
    Composition::replay(record, &run.slots, branch, narrative, &versions(&run.start), &random_state())
}

#[test]
fn i18_a_recorded_three_engine_run_replays_into_an_edict_branch_clone_with_simulated_host_results_and_leaves_the_source_untouched() {
    let run = recorded_run();
    let record = &run.record;

    // The record holds every tick, every answer the agency and the narrative gave, and the start of the world.
    assert_eq!(record.recording.ticks.len(), 4);
    assert_eq!(record.start.world_hash, run.start.state_hash());
    assert_eq!(record.start.world_frontier, Provider::get_frontier(&run.start, nexus::journal::WORLD).unwrap());
    let eat: Vec<&RecordedIntent> = record.recording.ticks.iter().flat_map(|t| &t.submitted_intents).collect();
    assert!(eat.iter().all(|i| (i.action_type.as_str(), i.actor_ref.as_deref()) == ("example:eat", Some(ACTOR))));
    let ends: Vec<(i64, Vec<(Status, Option<nexus::ErrorCode>)>)> =
        record.recording.ticks.iter().map(|t| (t.target_tick, t.final_receipts.iter().map(|r| (r.status, r.code)).collect())).collect();
    assert_eq!(
        ends,
        vec![
            (2, vec![(Status::Completed, None)]),
            (3, vec![(Status::Completed, None)]),
            (4, vec![(Status::Failed, Some(nexus::ErrorCode::InsufficientResource))]),
            (5, vec![]),
        ],
        "the agency's three decisions and the world's answers: two meals, then too little food"
    );
    assert!(record.recording.decisions.iter().any(|d| matches!(&d.answer, RecordedAnswer::CollectDecisions(i) if !i.is_empty())));
    assert!(!record.narrative_answers.is_empty(), "the narrative's answers are recorded");
    assert!(record.recording.ticks[1].routed_requests.iter().any(|r| r.get("outcome") == Some(&s("queued"))), "the relief request was routed at tick 3");
    // The record is data: what a replay reads is what was written.
    let restored = RunRecord::from_value(&json::parse(&json::encode(&record.to_value())).unwrap()).unwrap();
    assert_eq!(&restored, record);

    // Nothing live is asked: the live engines are as the run left them, before and after every replay.
    let live = (fingerprint(&run.world), run.kernel.state_hash(), run.dom.state_hash());
    let source = fingerprint(&run.start);

    // Replay into a branch of the world as it was where the record began, with the agency's and the narrative's
    // answers simulated from the record.
    let mut branch = run.start.branch_clone();
    let reports = replay(&run, &restored, &mut branch, None).unwrap().unwrap_or_else(|d| panic!("{:?}", d.to_value()));
    assert_eq!(reports, run.reports, "the same reports, tick by tick");
    assert_eq!(fingerprint(&branch), fingerprint(&run.world), "the branch reached the world the run reached");
    assert_eq!(branch.events(), run.world.events());
    assert_eq!(branch.state().accounts["acct:person:1"].balance("example:food"), 1);
    assert_eq!(fingerprint(&run.start), source, "the world the branch was taken from is not changed");
    assert_eq!((fingerprint(&run.world), run.kernel.state_hash(), run.dom.state_hash()), live, "no live engine was asked");

    // The branch is the branch's own: what it does next reaches neither the source nor the live world.
    branch.submit_command(&cmd("branch:more", "core:produce", Value::map([("account", s("acct:person:1")), ("resource", s("example:food")), ("quantity", 9.into())]))).unwrap();
    branch.step().unwrap();
    assert_eq!(branch.state().accounts["acct:person:1"].balance("example:food"), 10);
    assert_eq!(fingerprint(&run.start), source);
    assert_eq!(fingerprint(&run.world), live.0);

    // A narrative that can be branched is run again instead of simulated: OMEN restored from its checkpoint where
    // the record began reaches the state the live narrative reached.
    let mut narrative = relief_domain(&run.start);
    narrative.restore_checkpoint(&run.dom_start).unwrap();
    let mut branch = run.start.branch_clone();
    let reports = replay(&run, record, &mut branch, Some(&mut narrative)).unwrap().unwrap_or_else(|d| panic!("{:?}", d.to_value()));
    assert_eq!(reports, run.reports);
    assert_eq!(narrative.state_hash(), run.dom.state_hash(), "OMEN run again on the branch reaches the live narrative's state");
    assert_eq!(fingerprint(&branch), fingerprint(&run.world));
    assert_eq!(fingerprint(&run.start), source);
    assert_eq!((fingerprint(&run.world), run.kernel.state_hash(), run.dom.state_hash()), live);
}

#[test]
fn i18_a_replay_given_other_host_results_or_another_world_reports_the_first_divergence() {
    let run = recorded_run();
    let record = &run.record;
    let source = fingerprint(&run.start);
    let entry_of = |tick: i64| record.entries.iter().position(|e| matches!(e, RunEntry::Step(s) if s.target_tick == tick)).unwrap();
    let tick_record = |tick: i64| {
        let RunEntry::Step(step) = &record.entries[entry_of(tick)] else { unreachable!() };
        let StepOutcome::Committed { tick: i, .. } = step.outcome else { panic!("tick {tick} committed") };
        (step, &record.recording.ticks[i])
    };

    // The agency's recorded answer is not the one the original gave: the eat intent asks for another action.
    let mut forged = record.clone();
    let answer = forged.recording.decisions.iter_mut().find(|d| matches!(&d.answer, RecordedAnswer::CollectDecisions(i) if !i.is_empty())).unwrap();
    let RecordedAnswer::CollectDecisions(intents) = &mut answer.answer else { unreachable!() };
    intents[0].action_type = "example:feast".into();
    let op = intents[0].operation_id.clone();
    let d = replay(&run, &forged, &mut run.start.branch_clone(), None).unwrap().expect_err("a forged answer diverges");
    let (_, t2) = tick_record(2);
    assert_eq!((d.report.tick, d.report.component.as_str(), d.input.as_deref(), d.entry), (2, "agency", Some("collect_decisions"), Some(entry_of(2))));
    assert_eq!(d.report.first_differing_receipt.as_deref(), Some(op.as_str()), "the operation whose intent is not the recorded one");
    assert_eq!(d.report.expected, json::hash(&Value::List(t2.submitted_intents.iter().map(RecordedIntent::to_value).collect())), "what the record holds");
    assert_ne!(d.report.actual, d.report.expected);
    assert_eq!(d.expected_frontier, t2.world_frontier, "the frontier the record holds");
    assert_eq!(nexus::record::Divergence::from_value(&d.to_value()).unwrap(), d, "the report is data");

    // The narrative's recorded answer is not the one the original gave: the relief request it hands over at tick 3
    // names another event. The composition routes it at tick 3's B6 and the world queues it, so the first thing that
    // differs is the world after tick 3: its state (the queued command), at the same committed frontier, with the same
    // events delivered. The replay stops there, before the forged request is committed.
    let mut forged = record.clone();
    let mut changed = 0;
    for a in forged.narrative_answers.iter_mut().filter(|a| a.call == "pending_requests") {
        let encoded = json::encode(&a.answer.to_value());
        if encoded.contains("example:relief_sent") {
            a.answer = RecordedAnswer::from_value(&json::parse(&encoded.replace("example:relief_sent", "example:rumour")).unwrap()).unwrap();
            changed += 1;
        }
    }
    assert!(changed > 0, "the record holds the narrative's request");
    let mut branch = run.start.branch_clone();
    let d = replay(&run, &forged, &mut branch, None).unwrap().expect_err("a forged narrative answer diverges");
    let (step3, t3) = tick_record(3);
    assert_eq!((d.report.tick, d.report.component.as_str(), d.input.as_deref(), d.entry), (3, "world", Some("step_tick 3"), Some(entry_of(3))));
    assert_eq!((d.report.expected.as_str(), d.report.actual.as_str()), (step3.component_hashes["world"].as_str(), branch.state_hash().as_str()));
    assert_eq!((d.expected_frontier.clone(), d.actual_frontier.clone()), (t3.world_frontier.clone(), t3.world_frontier.clone()), "the same committed frontier");
    assert_eq!(d.report.first_differing_event, None, "the same events were delivered");
    let queued = branch.command_log().iter().find(|i| i.parameters.get("event_type") == Some(&s("example:rumour"))).expect("the forged request reached the world");
    assert_eq!(queued.effective_tick, Some(4));
    assert!(!branch.events().iter().any(|e| e.event_type == "example:rumour"), "the replay stopped at the first divergence");

    // The branch holds a host input the original did not: a rumour queued for tick 4. A queued command is the
    // world's state, so the replay is refused where the record begins, with nothing run.
    let mut branch = run.start.branch_clone();
    let mut rumour = cmd("host:rumour", "core:emit", Value::map([("event_type", s("example:rumour"))]));
    rumour.effective_tick = Some(4);
    branch.submit_command(&rumour).unwrap();
    let before = fingerprint(&branch);
    let d = replay(&run, record, &mut branch, None).unwrap().expect_err("the branch was given another input");
    assert_eq!((d.report.tick, d.report.component.as_str(), d.entry, d.input.as_deref()), (1, "world", None, None));
    assert_eq!((d.report.expected.as_str(), d.report.actual.as_str()), (record.start.world_hash.as_str(), before.2.as_str()));
    assert_eq!((d.expected_frontier.as_ref(), d.actual_frontier.as_ref()), (Some(&record.start.world_frontier), Some(&record.start.world_frontier)), "same frontier, other state");
    assert_eq!(fingerprint(&branch), before, "nothing ran");

    // Another random state than the one the run began with.
    let d = Composition::replay(record, &run.slots, &mut run.start.branch_clone(), None, &versions(&run.start), &Value::map([("edict_seed", 2.into())])).unwrap().expect_err("another random state");
    assert_eq!((d.report.component.as_str(), d.input.as_deref(), d.entry), ("random_state", Some("random_state"), None));
    assert_eq!(d.report.expected, json::hash(&random_state()));

    // A branch of the world a tick on from where the record began: refused at the start, nothing run.
    let mut later = run.start.branch_clone();
    later.step().unwrap();
    let before = fingerprint(&later);
    let d = replay(&run, record, &mut later, None).unwrap().expect_err("another world");
    assert_eq!((d.report.component.as_str(), d.entry, d.report.expected.as_str()), ("world", None, record.start.world_hash.as_str()));
    assert_eq!(d.expected_frontier.as_ref(), Some(&record.start.world_frontier));
    assert_eq!(d.actual_frontier.as_ref().map(|f| f.tick), Some(2), "the frontier the branch is at");
    assert_eq!(fingerprint(&later), before, "nothing ran");

    assert_eq!(fingerprint(&run.start), source, "no replay touched the source");
}
