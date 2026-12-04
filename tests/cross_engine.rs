//! Tests that need more than one engine, moved here from the engines' own suites so that each engine builds
//! and passes with no other engine in its tree (NEXUS ARC-001, ARC-007; AGENTS.md boundaries). The test names
//! are unchanged, so a baseline still counts them. This composition may link several engines; an engine may not.

use animus::{ActionIntent, ActionOutcome, AnimusKernel, AgentRecord, IntentStatus, KernelConfig, Observation};
use nexus::{Intent, Observer, Result, Status, Value};
use oracle::algorithms::*;
use oracle::protocol::*;
use oracle::runtime::DecisionRuntime;
use omen::logic::CondExpr;
use omen::provider::{ReferenceNarrativeWorld, WorldView};
use omen::scenario;
use omen::{ContentPack, DomainConfig, GraphDef, NarrativeEffect, NodeDef, NodeKind, OmenDomain, OutcomeDef};
use std::collections::{BTreeMap, BTreeSet};

fn s(x: &str) -> Value {
    x.into()
}

// -----------------------------------------------------------------------------------------------------------
// From blackaxiom-animus/tests/animus_acceptance.rs

/// Phase 4 Autonomous Simulation Loop (EDICT + ORACLE + ANIMUS):
/// 1. Agent obtains permitted observations from EDICT.
/// 2. Updates its beliefs and motivations in ANIMUS.
/// 3. Requests a decision from ORACLE.
/// 4. Submits an intent to EDICT.
/// 5. Receives the committed outcome.
/// 6. Adapts its subsequent behavior (hunger drops -> switches from eating to resting).
#[test]
fn phase4_autonomous_loop_edict_oracle_animus() {
    // 1. Setup EDICT authoritative world
    let mut content = edict::Content::new();
    content.add_resource("example:food").unwrap();
    let mut world = edict::World::create(edict::WorldConfig::new("phase4", 1), content).unwrap();
    let mk = |id: &str, ty: &str, p: Value| Intent {
        operation_id: id.into(),
        issuer_id: "animus:1".into(),
        actor_ref: Some("person:1".into()),
        action_type: ty.into(),
        schema_version: 1,
        effective_tick: None,
        expected_revisions: Default::default(),
        execution_epoch: None,
        parameters: p,
    };
    world.submit_command(&mk("s1", "core:create_individual", Value::map([("id", s("person:1")), ("display_name", s("Ada"))]))).unwrap();
    world.submit_command(&mk("s2", "core:create_account", Value::map([("id", s("acct:1")), ("owner", s("person:1"))]))).unwrap();
    world.submit_command(&mk("s3", "core:produce", Value::map([("account", s("acct:1")), ("resource", s("example:food")), ("quantity", 5.into())]))).unwrap();
    world.step().unwrap();

    // 2. Setup ANIMUS persistent agent with high hunger
    let mut kernel = AnimusKernel::new(KernelConfig::new("animus:1", 1));
    let mut agent = AgentRecord::new("person:1", "villager");
    agent.needs.insert("hunger".into(), 800);
    kernel.create_agent(agent).unwrap();
    kernel.start().unwrap();

    let eval = UtilityEvaluator::default();
    let choose_with_oracle = |k: &AnimusKernel, food_available: i64| -> String {
        let hunger = k.agents["person:1"].needs["hunger"];
        let cands = vec![
            UtilityCandidate {
                id: "eat".into(),
                eligible: food_available >= 2,
                factors: BTreeMap::from([("hunger".into(), hunger)]),
                payload: Value::Null,
            },
            UtilityCandidate {
                id: "rest".into(),
                eligible: true,
                factors: BTreeMap::from([("comfort".into(), 300)]),
                payload: Value::Null,
            },
        ];
        eval.evaluate(&cands, 16).ranked[0].0.clone()
    };

    // Step A: Observe EDICT balance via permitted observer projection
    let obs = Observer::scoped("person:1", &[]);
    let bal_page = world.query(&Value::map([("kind", s("balance")), ("account", s("acct:1")), ("resource", s("example:food"))]), &obs).unwrap();
    let avail = bal_page.items[0].get("available").and_then(Value::as_int).unwrap();
    kernel.push_observation(Observation {
        recipient: "person:1".into(),
        subject: "acct:1".into(),
        predicate: "food".into(),
        value: avail.into(),
        tick: world.tick(),
        source: "edict".into(),
        confidence: 1000,
        expiry_tick: None, evidence: nexus::Value::Null
    }).unwrap();
    kernel.step(1, 10).unwrap();

    // Step B: Request decision from ORACLE -> chooses "eat" (hunger 800 > rest 300)
    let first_choice = choose_with_oracle(&kernel, kernel.beliefs["person:1"].get("acct:1", "food").as_int().unwrap());
    assert_eq!(first_choice, "eat");

    // Step C: Submit intent to EDICT & commit
    let eat_cmd = mk("eat:1", "core:consume", Value::map([("account", s("acct:1")), ("resource", s("example:food")), ("quantity", 2.into())]));
    world.submit_command(&eat_cmd).unwrap();
    world.step().unwrap();
    let receipt = world.command_status("eat:1").unwrap();
    assert_eq!(receipt.status, Status::Completed);
    assert_eq!(world.state().accounts["acct:1"].balance("example:food"), 3);

    // Step D: Deliver committed outcome back to ANIMUS -> hunger drops by 650 (800 -> 150)
    let epoch = kernel.fidelity.leases.current("person:1").unwrap().epoch;
    kernel.submit_intent(ActionIntent {
        intent_id: "eat:1".into(),
        agent_id: "person:1".into(),
        action_type: "eat".into(),
        parameters: Value::Null,
        requested_tick: 1,
        deadline_tick: Some(5),
        expected_revisions: BTreeMap::new(),
        idempotency_key: "eat:1".into(),
        execution_epoch: epoch,
        status: IntentStatus::Proposed,
        executor_id: "executor:default".into(),
        progress: 0,
        reservations: vec![],
    }).unwrap();
    kernel.apply_outcome(ActionOutcome {
        intent_id: "eat:1".into(),
        outcome_id: "out:eat:1".into(),
        status: IntentStatus::Committed,
        completion_tick: world.tick(),
        effects: Value::map([("satisfy_need", s("hunger")), ("amount", 650.into())]),
        event_refs: receipt.event_refs,
        reason_code: "COMMITTED".into(),
    }).unwrap();

    // Step E: Agent adapts subsequent behavior -> now chooses "rest" (300 > hunger 150)!
    let second_choice = choose_with_oracle(&kernel, 3);
    assert_eq!(second_choice, "rest");
    world.check_invariants().unwrap();
}

// -----------------------------------------------------------------------------------------------------------
// From blackaxiom-omen/tests/omen_acceptance.rs

/// AT-43: EDICT/PWSE adapter integration — OMEN evaluates against a live EDICT world via `WorldView`
/// and submits correlated world actions through EDICT's command gateway.
#[test]
fn at43_edict_world_adapter_integration() {
    struct EdictView<'a>(&'a edict::World);
    impl<'a> WorldView for EdictView<'a> {
        fn world_id(&self) -> &str { &self.0.state().world_id }
        fn tick(&self) -> i64 { self.0.tick() }
        fn revision(&self) -> u64 { self.0.state().revision }
        fn cursor(&self) -> u64 { self.0.frontier().cursor }
        fn capabilities(&self) -> BTreeSet<String> {
            BTreeSet::from(["state.query".into(), "history.read".into(), "action.submit".into(), "presentation.disclose".into()])
        }
        fn entity_available(&self, id: &str) -> Option<bool> {
            self.0.state().rec("individuals", id).map(|r| r.get("status").and_then(Value::as_str) == Some("active"))
        }
        fn entity_attr(&self, id: &str, key: &str) -> Option<Value> {
            self.0.state().entities.get(id)?.attrs.get(key).cloned()
        }
        fn entities_of_type(&self, etype: &str) -> Vec<String> {
            if etype == "individual" {
                self.0.state().recs("individuals").map(|(k, _)| k.clone()).collect()
            } else {
                vec![]
            }
        }
        fn relationship(&self, src: &str, dst: &str, dim: &str) -> Option<i64> {
            self.0.state().rec("relationship_dimensions", &format!("dim:{dim}:{src}>{dst}")).and_then(|r| r.get("value")).and_then(Value::as_int)
        }
        fn observer_knows(&self, obs: &str, fact_id: &str) -> Option<bool> {
            Some(self.0.state().rec("beliefs", &format!("belief:{obs}:{fact_id}")).is_some())
        }
        fn fact(&self, key: &str) -> Option<Value> {
            self.0.state().rec("facts", key).and_then(|r| r.get("value")).cloned()
        }
        fn events_since(&self, after_cursor: u64) -> Vec<nexus::Event> {
            self.0.events().iter().filter(|e| e.sequence > after_cursor).cloned().collect()
        }
    }

    // Create a live EDICT world with a food crisis event
    let mut ec = edict::Content::new();
    ec.add_resource("example:food").unwrap();
    let mut world = edict::World::create(edict::WorldConfig::new("edict_omen", 1), ec).unwrap();
    let mk = |id: &str, ty: &str, p: Value| Intent {
        operation_id: id.into(),
        issuer_id: "omen:adapter".into(),
        actor_ref: None,
        action_type: ty.into(),
        schema_version: 1,
        effective_tick: None,
        expected_revisions: Default::default(),
        execution_epoch: None,
        parameters: p,
    };
    world.submit_command(&mk("c1", "core:create_individual", Value::map([("id", s("person:1")), ("display_name", s("P1"))]))).unwrap();
    world.submit_command(&mk("c2", "core:emit", Value::map([("event_type", s("example:shortage"))]))).unwrap();
    world.step().unwrap();

    // OMEN graph reacts to EDICT's committed event and emits a world action request
    let mut pack = ContentPack::new("omen:edict_pack", "1");
    let mut g = GraphDef::new("omen:relief", 1);
    let mut n = NodeDef::new("omen:dispatch_relief", "arc", NodeKind::WorldAction);
    n.eligibility = CondExpr::EventOccurred { event_type: "example:shortage".into() };
    n.start_effects = vec![NarrativeEffect::RequestWorldAction {
        action_type: "core:emit".into(),
        actor_role: None,
        parameters: Value::map([("event_type", s("example:relief_sent"))]),
    }];
    n.outcomes = vec![OutcomeDef { id: "sent".into(), when: CondExpr::RequestResultIs { expected: "completed".into() }, order: Some(1), effects: vec![] }];
    g.add_node(n);
    pack.add_graph(g);

    let view = EdictView(&world);
    let mut dom = OmenDomain::create_domain(DomainConfig::new("d", "edict_omen", 1), pack, &view.capabilities()).unwrap();
    let inst = dom.instantiate_graph("omen:relief", BTreeMap::new(), "i1").unwrap();
    dom.process_epoch(&view, 10).unwrap();

    // Adapter routes OMEN's pending outbox request to EDICT, commits tick, and reports terminal result back to OMEN
    let req = dom.read_pending_requests(Some("world")).pop().expect("expected world action request");
    world.submit_command(&mk(&req.request_id, &req.action_type, req.parameters.clone())).unwrap();
    world.step().unwrap();
    let rec = world.command_status(&req.request_id).unwrap();
    assert_eq!(rec.status, nexus::Status::Completed);

    dom.submit_input("res:1", "core:record_task_result", None, Value::map([("request_id", s(&req.request_id)), ("status", s("completed"))])).unwrap();
    dom.process_epoch(&EdictView(&world), 10).unwrap();
    assert_eq!(dom.instances[&inst].status, omen::InstanceStatus::Resolved);
    assert!(world.events().iter().any(|e| e.event_type == "example:relief_sent"));
    dom.check_invariants().unwrap();
    world.check_invariants().unwrap();

    // NEXUS common protocol conformance on OMEN
    let mut conf_dom = OmenDomain::create_domain(
        DomainConfig::new("conf", "inquiry_world", 1),
        scenario::inquiry_pack(),
        &ReferenceNarrativeWorld::new("inquiry_world").capabilities(),
    )
    .unwrap();
    let inst_id = conf_dom
        .instantiate_graph("example:inquiry", BTreeMap::from([("reviewer_id".into(), s("person:reviewer"))]), "init:1")
        .unwrap();
    let intent = Intent {
        operation_id: "omen:op:1".into(),
        issuer_id: "host:test".into(),
        actor_ref: None,
        action_type: "core:suspend_instance".into(),
        schema_version: 1,
        effective_tick: None,
        expected_revisions: Default::default(),
        execution_epoch: None,
        parameters: Value::map([("instance_id", s(&inst_id))]),
    };
    nexus::conformance::check_submission_contract(&mut conf_dom, nexus::journal::NARRATIVE, &intent).unwrap();
    nexus::conformance::check_stale_cursor(&conf_dom, nexus::journal::NARRATIVE).unwrap();
    nexus::conformance::check_filtered_cursor(&conf_dom, nexus::journal::NARRATIVE, "secret").unwrap();
    nexus::conformance::check_scope_and_through(&conf_dom, nexus::journal::NARRATIVE).unwrap();
}

// -----------------------------------------------------------------------------------------------------------
// From blackaxiom-oracle/tests/oracle_acceptance.rs

/// D-30: ORACLE integrates with EDICT's Phase-6 DecisionHook using observer-scoped state and EDICT's intent resolver.
#[test]
fn d30_edict_phase6_decision_hook_integration() {
    #[derive(Clone)]
    struct OracleEdictHook {
        util: UtilityEvaluator,
    }
    impl edict::DecisionHook for OracleEdictHook {
        fn collect(&mut self, view: &dyn nexus::Provider, observer: &nexus::Observer, tick: i64, budget: usize) -> Result<Vec<edict::AutonomousIntent>> {
            if tick != 2 {
                return Ok(vec![]);
            }
            let page = view.query_at(None, &Value::map([("kind", "balance".into()), ("account", s("acct:1")), ("resource", s("example:food"))]), observer)?;
            let bal = page.items[0].get("available").and_then(Value::as_int).unwrap_or(0);
            let cands = vec![
                UtilityCandidate {
                    id: "core:consume".into(),
                    eligible: bal >= 2,
                    factors: BTreeMap::from([("hunger".into(), 800)]),
                    payload: Value::map([("account", s("acct:1")), ("resource", s("example:food")), ("quantity", 2.into())]),
                },
                UtilityCandidate {
                    id: "core:produce".into(),
                    eligible: true,
                    factors: BTreeMap::from([("stock".into(), 300)]),
                    payload: Value::map([("account", s("acct:1")), ("resource", s("example:food")), ("quantity", 1.into())]),
                },
            ];
            let ranked = self.util.evaluate(&cands, budget as u64);
            let Some((act, sc, params)) = ranked.ranked.into_iter().next() else { return Ok(vec![]) };
            Ok(vec![edict::AutonomousIntent {
                intent_id: format!("oracle:{tick}:person:1"),
                actor_id: "person:1".into(),
                action_id: act,
                parameters: params,
                priority: sc,
                due_tick: tick,
            }])
        }
        fn boxed_clone(&self) -> Box<dyn edict::DecisionHook> {
            Box::new(self.clone())
        }
    }

    let mut content = edict::Content::new();
    content.add_resource("example:food").unwrap();
    let mut world = edict::World::create(edict::WorldConfig::new("oracle_edict", 1), content).unwrap();
    let mk = |id: &str, ty: &str, p: Value| nexus::Intent {
        operation_id: id.into(),
        issuer_id: "host:t".into(),
        actor_ref: None,
        action_type: ty.into(),
        schema_version: 1,
        effective_tick: None,
        expected_revisions: Default::default(),
        execution_epoch: None,
        parameters: p,
    };
    world.submit_command(&mk("c1", "core:create_individual", Value::map([("id", s("person:1")), ("display_name", s("P1"))]))).unwrap();
    world.submit_command(&mk("c2", "core:create_account", Value::map([("id", s("acct:1")), ("owner", s("person:1"))]))).unwrap();
    world.submit_command(&mk("c3", "core:produce", Value::map([("account", s("acct:1")), ("resource", s("example:food")), ("quantity", 5.into())]))).unwrap();
    world.step().unwrap();

    world.set_decision_hook(Box::new(OracleEdictHook { util: UtilityEvaluator::default() }));
    world.step().unwrap();
    assert_eq!(world.state().accounts["acct:1"].balance("example:food"), 3);
    world.check_invariants().unwrap();

    // NEXUS common protocol conformance on ORACLE
    let mut rt = DecisionRuntime::new(1);
    rt.register_provider(Box::new(UtilityProvider::new("native:utility", UtilityEvaluator::default()).unwrap())).unwrap();
    // A submitted intent begins a real job: the receipt is checked on what the runtime did.
    let intent = nexus::Intent {
        operation_id: "oracle:op:1".into(),
        issuer_id: "host:test".into(),
        actor_ref: None,
        action_type: "decision.begin".into(),
        schema_version: 1,
        effective_tick: None,
        expected_revisions: Default::default(),
        execution_epoch: None,
        parameters: Value::map([
            ("provider_id", "native:utility".into()),
            ("context", DecisionContext::new("job:conformance", "agent:1", DecisionStage::ActionSelection, 1, 1).to_value()),
        ]),
    };
    nexus::conformance::check_submission_contract(&mut rt, nexus::journal::DECISION, &intent).unwrap();
    let began = nexus::Provider::status(&rt, "oracle:op:1").unwrap();
    assert_eq!(began.external_task_id.as_deref(), Some("job:conformance"), "{began:?}");
    assert_eq!(nexus::Provider::submit(&mut rt, &nexus::Intent { operation_id: "oracle:op:2".into(), action_type: "oracle:ping".into(), ..intent.clone() }).unwrap().status, nexus::Status::Rejected);
    nexus::conformance::check_stale_cursor(&rt, nexus::journal::DECISION).unwrap();
    nexus::conformance::check_filtered_cursor(&rt, nexus::journal::DECISION, "restricted").unwrap();
    nexus::conformance::check_scope_and_through(&rt, nexus::journal::DECISION).unwrap();
}
