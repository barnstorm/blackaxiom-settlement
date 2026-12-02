//! The same-tick profile end to end (NEXUS §11 B1 to B3; I-07): EDICT's phase 6 is filled by ANIMUS through the
//! contract. ANIMUS reads the committed world as a Provider, decides, and its intent is resolved in the same tick;
//! its provisional decision state is committed when the tick commits and would be discarded if the tick failed.

use animus::kernel::{AnimusKernel, KernelConfig};
use animus::motivation::{AgentActionDef, GoalDef};
use animus::types::AgentRecord;
use edict::{CollectorHook, Content, World, WorldConfig};
use nexus::{Intent, Observer, Value};
use oracle::algorithms::GoapState;
use std::collections::BTreeSet;

fn cmd(id: &str, ty: &str, p: Value) -> Intent {
    Intent { operation_id: id.into(), issuer_id: "host".into(), actor_ref: None, action_type: ty.into(), schema_version: 1, effective_tick: None, expected_revision: None, execution_epoch: None, parameters: p }
}

fn eat_action() -> AgentActionDef {
    AgentActionDef {
        id: "action:eat".into(),
        preconditions: GoapState::new(),
        predicted_effects: GoapState::from([("agent.fed".to_string(), true.into())]),
        cost: 1,
        duration_ticks: 1,
        required_capabilities: BTreeSet::new(),
        required_reservations: vec![],
        interruptible: true,
        parameters: vec![],
    }
}

#[test]
fn i07_animus_decides_inside_edicts_tick_through_the_contract() {
    // The world: a person with an account holding food, and a content action that eats from it.
    let mut content = Content::new();
    content.add_resource("example:food").unwrap();
    content
        .add_action(&nexus::json::parse(r#"{"id":"action:eat","command":"core:consume","parameters":{"account":{"lit":"acct:1"},"resource":{"lit":"example:food"},"quantity":{"lit":2}}}"#).unwrap())
        .unwrap();
    let mut world = World::create(WorldConfig::new("same_tick", 1), content).unwrap();
    let s = |x: &str| Value::from(x);
    world.submit_command(&cmd("s1", "core:create_individual", Value::map([("id", s("person:1")), ("display_name", s("Ada"))]))).unwrap();
    world.submit_command(&cmd("s2", "core:create_account", Value::map([("id", s("acct:1")), ("owner", s("person:1"))]))).unwrap();
    world.submit_command(&cmd("s3", "core:produce", Value::map([("account", s("acct:1")), ("resource", s("example:food")), ("quantity", 5.into())]))).unwrap();
    world.step().unwrap();

    // The agency: a kernel with no world of its own, one hungry actor, one goal and one action.
    let mut kernel = AnimusKernel::new(KernelConfig::new("animus:same_tick", 1));
    kernel.goals = vec![GoalDef {
        id: "goal:fed".into(),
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
    kernel.actions = vec![eat_action()];
    kernel.create_agent(AgentRecord::new("person:1", "default")).unwrap();
    kernel.start().unwrap();

    // EDICT's phase 6 is filled by the kernel through the contract.
    world.set_decision_hook(Box::new(CollectorHook::new(kernel, "edict:same_tick")));
    world.step().unwrap();
    assert_eq!(world.tick(), 2);
    assert_eq!(world.state().accounts["acct:1"].balance("example:food"), 3, "the actor's intent was resolved in the tick it was decided");
    let intent_id = world.state().receipts.keys().find(|id| id.starts_with("intent.")).expect("the kernel's intent left a receipt").clone();
    let receipt = world.command_status(&intent_id).unwrap();
    assert_eq!(receipt.status, nexus::Status::Completed, "{receipt:?}");

    // A second tick: the hook is cloned with the world's state only through boxed_clone; here the same hook keeps
    // running and has nothing more to do (the goal is met as far as the actor believes).
    world.step().unwrap();
    assert_eq!(world.state().accounts["acct:1"].balance("example:food"), 3, "no second helping: the actor acts on what it believes");
    let _ = Observer::unrestricted("test");
}
use std::rc::Rc;

/// A kernel shared between the test and the hook, so the test can pause and resume it in place.
#[derive(Clone)]
struct Shared(Rc<std::cell::RefCell<AnimusKernel>>);

impl nexus::DecisionCollector for Shared {
    fn collect_decisions(&mut self, tx: &str, tick: i64, world: &dyn nexus::Provider, o: &nexus::Observer, budget: usize) -> nexus::Result<Vec<nexus::Intent>> {
        nexus::DecisionCollector::collect_decisions(&mut *self.0.borrow_mut(), tx, tick, world, o, budget)
    }
    fn commit_decisions(&mut self, tx: &str) -> nexus::Result<()> {
        nexus::DecisionCollector::commit_decisions(&mut *self.0.borrow_mut(), tx)
    }
    fn abort_decisions(&mut self, tx: &str) -> nexus::Result<()> {
        nexus::DecisionCollector::abort_decisions(&mut *self.0.borrow_mut(), tx)
    }
    fn observe_events(&mut self, events: &[nexus::Event]) -> nexus::Result<()> {
        nexus::DecisionCollector::observe_events(&mut *self.0.borrow_mut(), events)
    }
    fn apply_outcome(&mut self, r: &nexus::Receipt) -> nexus::Result<()> {
        nexus::DecisionCollector::apply_outcome(&mut *self.0.borrow_mut(), r)
    }
}

fn resume_through_hook(world: &mut World) {
    let _ = world;
}

fn setup() -> (World, AnimusKernel) {
    let mut content = Content::new();
    content.add_resource("example:food").unwrap();
    content
        .add_action(&nexus::json::parse(r#"{"id":"action:eat","command":"core:consume","parameters":{"account":{"lit":"acct:1"},"resource":{"lit":"example:food"},"quantity":{"lit":2}}}"#).unwrap())
        .unwrap();
    let mut world = World::create(WorldConfig::new("same_tick", 1), content).unwrap();
    let s = |x: &str| Value::from(x);
    world.submit_command(&cmd("s1", "core:create_individual", Value::map([("id", s("person:1")), ("display_name", s("Ada"))]))).unwrap();
    world.submit_command(&cmd("s2", "core:create_account", Value::map([("id", s("acct:1")), ("owner", s("person:1"))]))).unwrap();
    world.submit_command(&cmd("s3", "core:produce", Value::map([("account", s("acct:1")), ("resource", s("example:food")), ("quantity", 5.into())]))).unwrap();
    world.step().unwrap();
    let mut kernel = AnimusKernel::new(KernelConfig::new("animus:same_tick", 1));
    kernel.goals = vec![GoalDef {
        id: "goal:fed".into(), priority_class: 1, urgency: 500, preference: 0, obligation: 0, expected_benefit: 0, estimated_cost: 0, risk: 0,
        desired_state: GoapState::from([("agent.fed".to_string(), true.into())]), min_commitment_ticks: 1, interruptible: true,
        need_trigger: None, eligibility: GoapState::new(), terms: vec![],
    }];
    kernel.actions = vec![eat_action()];
    kernel.create_agent(AgentRecord::new("person:1", "default")).unwrap();
    kernel.start().unwrap();
    (world, kernel)
}

/// I-08: a failed world tick restores the provisional decision state of the collector. Here the failure is the
/// collector's own (a paused kernel cannot step): the world rolls back, nothing it collected happens, and the
/// kernel's provisional cycle is discarded so the next tick starts clean.
#[test]
fn i08_a_failed_tick_rolls_the_world_back_and_discards_the_collector_provisional_state() {
    let (mut world, kernel) = setup();
    let kernel = Shared(Rc::new(std::cell::RefCell::new(kernel)));
    kernel.0.borrow_mut().pause().unwrap();
    let hook = CollectorHook::new(kernel.clone(), "edict:same_tick");
    world.set_decision_hook(Box::new(hook));
    let before = (world.tick(), world.state().accounts["acct:1"].balance("example:food"), world.state_hash());
    let err = world.step().unwrap_err();
    assert_eq!(err.code, nexus::ErrorCode::InvalidTransition, "the kernel refused to step: {err}");
    assert_eq!((world.tick(), world.state().accounts["acct:1"].balance("example:food"), world.state_hash()), before, "the world is as it was before the tick");
    world.check_invariants().unwrap();
    // Resume the kernel: the next tick decides and commits cleanly (the aborted cycle left nothing behind).
    kernel.0.borrow_mut().start().unwrap();
    world.step().unwrap();
    assert_eq!(world.state().accounts["acct:1"].balance("example:food"), 3, "after the failed tick the next one commits");
}

