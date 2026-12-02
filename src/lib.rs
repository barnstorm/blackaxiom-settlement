//! First BlackAxiom integrated application:
//! 20 Agents | 3 Factions | 8 Locations | 4 Resources | 10 Action Types | 3 OMEN Progression Graphs
//! Orchestrated cleanly through NEXUS + EDICT + ORACLE + ANIMUS + OMEN.

use animus::beliefs::Observation;
use animus::{ActionIntent, ActionOutcome, AgentRecord, AnimusKernel, CollectiveAgent, IntentStatus, KernelConfig};
use edict::{Content, World, WorldConfig};
use nexus::{
    Barrier, ComponentCheckpoint, CoordinatedCheckpoint, Coordinator, CoordinatorLimits, Frontier,
    Intent, Observer, Revision, Result, Status, Tick, TxDecision, Value,
};
use omen::logic::{CondExpr, TriBool};
use omen::provider::{ProviderWorldEvent, WorldView};
use omen::{
    ContentPack, ControlPolicy, DomainConfig, GraphDef, NarrativeEffect, NodeDef, NodeKind,
    ObligationDef, ObligationStatus, OmenDomain, OutcomeDef, RoleDef,
};
use oracle::algorithms::{UtilityCandidate, UtilityEvaluator};
use std::collections::{BTreeMap, BTreeSet};

pub const FOOD: &str = "sim:food";
pub const TIMBER: &str = "sim:timber";
pub const ORE: &str = "sim:ore";
pub const CURRENCY: &str = "sim:currency";

pub const LOCATIONS: [(&str, &str, i64, i64); 8] = [
    ("place:capital", "Capital", 420, 260),
    ("place:market", "Market", 260, 180),
    ("place:granary", "Granary", 140, 320),
    ("place:forest", "Forest", 240, 460),
    ("place:quarry", "Quarry", 600, 440),
    ("place:riverport", "Riverport", 620, 180),
    ("place:outpost", "Outpost", 760, 300),
    ("place:crossroads", "Crossroads", 440, 400),
];

pub const ROUTES: [(&str, &str, i64); 11] = [
    ("place:capital", "place:market", 2),
    ("place:capital", "place:riverport", 2),
    ("place:capital", "place:crossroads", 2),
    ("place:market", "place:granary", 2),
    ("place:granary", "place:forest", 3),
    ("place:forest", "place:crossroads", 2),
    ("place:crossroads", "place:quarry", 2),
    ("place:quarry", "place:outpost", 3),
    ("place:riverport", "place:outpost", 2),
    ("place:market", "place:crossroads", 3),
    ("place:riverport", "place:quarry", 3),
];

pub const FACTIONS: [(&str, &str); 3] = [
    ("inst:merchants", "Merchants Guild"),
    ("inst:foresters", "Foresters Collective"),
    ("inst:miners", "Quarry Syndicate"),
];

pub const ACTION_TYPES: [&str; 10] = [
    "produce_food",
    "produce_timber",
    "produce_ore",
    "consume_food",
    "travel",
    "trade",
    "offer_commitment",
    "settle_commitment",
    "share_report",
    "rest",
];

fn s(x: &str) -> Value {
    x.into()
}

fn cmd(id: &str, actor: Option<&str>, ty: &str, params: Value) -> Intent {
    Intent {
        operation_id: id.into(),
        issuer_id: "settlement:coord".into(),
        actor_ref: actor.map(str::to_string),
        action_type: ty.into(),
        schema_version: 1,
        effective_tick: None,
        expected_revision: None,
        execution_epoch: None,
        parameters: params,
    }
}

/// Read-only `WorldView` adapter exposing EDICT's committed state to OMEN.
struct EdictWorldView<'a>(&'a World);

impl<'a> WorldView for EdictWorldView<'a> {
    fn world_id(&self) -> &str {
        &self.0.state().world_id
    }
    fn tick(&self) -> Tick {
        self.0.tick()
    }
    fn revision(&self) -> u64 {
        self.0.state().revision
    }
    fn cursor(&self) -> u64 {
        self.0.frontier().cursor
    }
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
        self.0
            .state()
            .rec("relationship_dimensions", &format!("dim:{dim}:{src}>{dst}"))
            .and_then(|r| r.get("value"))
            .and_then(Value::as_int)
    }
    fn observer_knows(&self, obs: &str, fact_id: &str) -> Option<bool> {
        Some(self.0.state().rec("beliefs", &format!("belief:{obs}:{fact_id}")).is_some())
    }
    fn fact(&self, key: &str) -> Option<Value> {
        self.0.state().rec("facts", key).and_then(|r| r.get("value")).cloned()
    }
    fn events_since(&self, after_cursor: u64) -> Vec<ProviderWorldEvent> {
        self.0
            .events()
            .iter()
            .filter(|e| e.sequence > after_cursor)
            .map(|e| ProviderWorldEvent { sequence: e.sequence, tick: e.tick, event_type: e.event_type.clone(), payload: e.payload.clone() })
            .collect()
    }
}

/// Builds the 3 OMEN progression graphs: `sim:shortage_crisis`, `sim:trade_charter`, `sim:faction_alliance`.
pub fn build_omen_pack() -> ContentPack {
    let mut pack = ContentPack::new("sim:settlement_pack", "1.0.0");
    pack.required_capabilities.insert("state.query".into());
    pack.required_capabilities.insert("history.read".into());

    // Graph 1: Shortage Crisis
    let mut g1 = GraphDef::new("sim:shortage_crisis", 1);
    g1.add_obligation(ObligationDef {
        id: "sim:relieve_shortage".into(),
        open_on: "sim:detect_shortage".into(),
        permitted_dispositions: vec!["relieved".into(), "escalated".into()],
        deadline_ticks: 15,
        escalation: vec![],
        closure_required: true,
    });
    let mut n1_open = NodeDef::new("sim:detect_shortage", "crisis", NodeKind::Observe);
    n1_open.policy = ControlPolicy::Observational;
    n1_open.eligibility = CondExpr::EventOccurred { event_type: "sim:food_shortage".into() };
    n1_open.outcomes = vec![OutcomeDef {
        id: "detected".into(),
        when: CondExpr::Lit(TriBool::True),
        order: Some(1),
        effects: vec![NarrativeEffect::EstablishAssertion { proposition: "sim:shortage_active".into(), perspective: "settlement".into() }],
    }];
    g1.add_node(n1_open);

    let mut n1_resolve = NodeDef::new("sim:shortage_relieved", "crisis", NodeKind::Narrative);
    n1_resolve.eligibility = CondExpr::All(vec![
        CondExpr::HasAssertion { proposition: "sim:shortage_active".into() },
        CondExpr::EventOccurred { event_type: "resource.produced".into() },
    ]);
    n1_resolve.outcomes = vec![OutcomeDef {
        id: "relieved".into(),
        when: CondExpr::Lit(TriBool::True),
        order: Some(1),
        effects: vec![NarrativeEffect::DisposeObligation {
            obligation_def_id: "sim:relieve_shortage".into(),
            disposition: "relieved".into(),
            terminal_status: ObligationStatus::Fulfilled,
        }],
    }];
    g1.add_node(n1_resolve);
    pack.add_graph(g1);

    // Graph 2: Trade Charter
    let mut g2 = GraphDef::new("sim:trade_charter", 1);
    g2.add_role(RoleDef::dynamic("sim:sponsor", "individual"));
    let mut n2 = NodeDef::new("sim:ratify_charter", "trade", NodeKind::Narrative);
    n2.roles = vec!["sim:sponsor".into()];
    n2.eligibility = CondExpr::EventOccurred { event_type: "resource.transferred".into() };
    n2.outcomes = vec![OutcomeDef {
        id: "ratified".into(),
        when: CondExpr::Lit(TriBool::True),
        order: Some(1),
        effects: vec![NarrativeEffect::EstablishAssertion { proposition: "sim:charter_active".into(), perspective: "merchants".into() }],
    }];
    g2.add_node(n2);
    pack.add_graph(g2);

    // Graph 3: Faction Alliance (with audience disclosure gate)
    let mut g3 = GraphDef::new("sim:faction_alliance", 1);
    let mut r_a = RoleDef::dynamic("sim:envoy_a", "individual");
    r_a.mode = omen::RoleMode::Fixed("person:1".into());
    let mut r_b = RoleDef::dynamic("sim:envoy_b", "individual");
    r_b.mode = omen::RoleMode::Fixed("person:2".into());
    g3.add_role(r_a);
    g3.add_role(r_b);
    let mut n3_disc = NodeDef::new("sim:announce_alliance", "diplomacy", NodeKind::Disclose);
    n3_disc.roles = vec!["sim:envoy_a".into(), "sim:envoy_b".into()];
    n3_disc.eligibility = CondExpr::RelationshipAtLeast {
        source_role: "sim:envoy_a".into(),
        target_role: "sim:envoy_b".into(),
        dimension: "trust".into(),
        min_value: 650,
    };
    n3_disc.start_effects = vec![NarrativeEffect::RequestDisclosure {
        audience_id: "audience:settlement".into(),
        content_ref: "sim:alliance_treaty".into(),
        parameters: Value::map([("treaty", "Merchants-Foresters Compact".into())]),
    }];
    n3_disc.outcomes = vec![OutcomeDef {
        id: "announced".into(),
        when: CondExpr::RequestResultIs { expected: "completed".into() },
        order: Some(1),
        effects: vec![NarrativeEffect::EstablishAssertion { proposition: "sim:alliance_signed".into(), perspective: "settlement".into() }],
    }];
    g3.add_node(n3_disc);
    pack.add_graph(g3);

    pack
}

/// Complete integrated BlackAxiom settlement simulation.
pub struct SettlementSim {
    pub seed: u64,
    pub pack_hash: String,
    pub coordinator: Coordinator,
    pub world: World,
    pub animus: AnimusKernel,
    pub omen: OmenDomain,
    pub evaluator: UtilityEvaluator,
    pub graph_instances: BTreeMap<String, String>,
    pub last_actions: BTreeMap<String, String>,
    op_seq: u64,
}

impl SettlementSim {
    pub fn new(seed: u64) -> Result<Self> {
        let mut content = Content::new();
        for r in [FOOD, TIMBER, ORE, CURRENCY] {
            content.add_resource(r)?;
        }
        let mut world = World::create(WorldConfig::new("settlement", seed), content)?;

        let mut seq = 1u64;
        let mut submit = |w: &mut World, ty: &str, p: Value| -> Result<()> {
            let id = format!("init:{seq:04}");
            seq += 1;
            let r = w.submit_command(&cmd(&id, None, ty, p))?;
            if r.status == Status::Rejected {
                return Err(nexus::NexusError::new(nexus::ErrorCode::Internal, format!("init {ty} rejected: {}", r.message)));
            }
            Ok(())
        };

        // 8 locations + 11 bidirectional routes
        for (id, name, _, _) in LOCATIONS {
            submit(&mut world, "core:create_place", Value::map([("id", s(id)), ("name", s(name)), ("capacity", 20.into())]))?;
        }
        for (a, b, cost) in ROUTES {
            submit(&mut world, "core:link_places", Value::map([("from", s(a)), ("to", s(b)), ("cost", cost.into()), ("bidirectional", true.into())]))?;
        }

        // 3 factions
        for (fid, fname) in FACTIONS {
            submit(&mut world, "core:create_institution", Value::map([("id", s(fid)), ("name", s(fname))]))?;
        }
        submit(&mut world, "core:define_dimension", Value::map([("name", s("trust")), ("min", 0.into()), ("max", 1000.into()), ("initial", 500.into()), ("decay", 0.into())]))?;

        // 20 agents across 3 factions and 8 locations
        let mut animus = AnimusKernel::new(KernelConfig::new("settlement_animus", seed));
        for (fid, _) in FACTIONS {
            let mut col = CollectiveAgent::new(fid);
            col.delegated_scopes.insert("*".into());
            animus.register_collective(col)?;
        }

        for i in 1..=20usize {
            let pid = format!("person:{i}");
            let aid = format!("account:person:{i}");
            let (fid, _) = FACTIONS[(i - 1) % 3];
            let (loc, _, _, _) = LOCATIONS[(i - 1) % 8];
            let role_cap = match (i - 1) % 3 {
                0 => "trader",
                1 => "forester",
                _ => "miner",
            };
            submit(
                &mut world,
                "core:create_individual",
                Value::map([
                    ("id", s(&pid)),
                    ("display_name", s(&format!("Agent {i}"))),
                    ("place", s(loc)),
                    ("capabilities", Value::List(vec![s(role_cap), s("travel")])),
                ]),
            )?;
            submit(&mut world, "core:create_account", Value::map([("id", s(&aid)), ("owner", s(&pid))]))?;
            submit(&mut world, "core:add_member", Value::map([("institution", s(fid)), ("individual", s(&pid))]))?;
            submit(&mut world, "core:produce", Value::map([("account", s(&aid)), ("resource", s(FOOD)), ("quantity", (4 + (i as i64 % 4)).into())]))?;
            submit(&mut world, "core:produce", Value::map([("account", s(&aid)), ("resource", s(CURRENCY)), ("quantity", 25.into())]))?;
            if role_cap == "forester" {
                submit(&mut world, "core:produce", Value::map([("account", s(&aid)), ("resource", s(TIMBER)), ("quantity", 6.into())]))?;
            }
            if role_cap == "miner" {
                submit(&mut world, "core:produce", Value::map([("account", s(&aid)), ("resource", s(ORE)), ("quantity", 6.into())]))?;
            }

            let mut ag = AgentRecord::new(&pid, role_cap);
            ag.location = Some(loc.into());
            ag.needs.insert("hunger".into(), 250 + ((i as i64 * 37) % 350));
            ag.needs.insert("fatigue".into(), 100 + ((i as i64 * 29) % 250));
            ag.memberships.insert(fid.into());
            ag.capabilities.insert(role_cap.into());
            animus.create_agent(ag)?;
        }

        // Initial cross-faction trust (below 650 alliance threshold)
        submit(&mut world, "core:set_dimension", Value::map([("from", s("person:1")), ("to", s("person:2")), ("dimension", s("trust")), ("value", 550.into())]))?;
        world.step()?;
        animus.start()?;

        // 3 OMEN progression graphs
        let pack = build_omen_pack();
        let caps = EdictWorldView(&world).capabilities();
        let mut omen = OmenDomain::create_domain(DomainConfig::new("settlement_omen", "settlement", seed), pack, &caps)?;
        let mut graph_instances = BTreeMap::new();
        for gid in ["sim:shortage_crisis", "sim:trade_charter", "sim:faction_alliance"] {
            let iid = omen.instantiate_graph(gid, BTreeMap::new(), &format!("omen:init:{gid}"))?;
            graph_instances.insert(gid.into(), iid);
        }
        omen.process_epoch(&EdictWorldView(&world), 32)?;

        Ok(SettlementSim {
            seed,
            pack_hash: omen.content.manifest_hash(),
            coordinator: Coordinator::new("settlement_session", CoordinatorLimits::default()),
            world,
            animus,
            omen,
            evaluator: UtilityEvaluator::default(),
            graph_instances,
            last_actions: BTreeMap::new(),
            op_seq: seq,
        })
    }

    /// Hot-loads a narrative into OMEN against the live EDICT world: the readable content pack a host reads
    /// (what `omen::load::content_pack` loads; SCRIBE's `.cngpack.json` export). No editor code takes part.
    pub fn load_pack(&mut self, path: &str) -> Result<()> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| nexus::NexusError::new(nexus::ErrorCode::UnknownReference, format!("read {path}: {e}")))?;
        let pack = omen::load::content_pack(&nexus::json::parse(&text)?)?;
        self.load_omen_pack(pack)
    }

    /// The name hosts know (kept so no host changes): the file is the readable pack, not a binary.
    pub fn load_cngb(&mut self, path: &str) -> Result<()> {
        self.load_pack(path)
    }

    fn load_omen_pack(&mut self, pack: omen::ContentPack) -> Result<()> {
        let caps = EdictWorldView(&self.world).capabilities();
        let pack_hash = omen::OmenDomain::validate_content(&pack).manifest_hash;
        let mut omen = OmenDomain::create_domain(DomainConfig::new("settlement_omen", "settlement", self.seed), pack, &caps)?;
        let mut graph_instances = BTreeMap::new();
        let gids: Vec<String> = omen.content.graphs.keys().cloned().collect();
        for gid in gids {
            let iid = omen.instantiate_graph(&gid, BTreeMap::new(), &format!("omen:cngb:{gid}"))?;
            graph_instances.insert(gid, iid);
        }
        omen.process_epoch(&EdictWorldView(&self.world), 32)?;
        self.pack_hash = pack_hash;
        self.omen = omen;
        self.graph_instances = graph_instances;
        Ok(())
    }

    pub fn tick(&self) -> Tick {
        self.world.tick()
    }

    fn next_op(&mut self, prefix: &str) -> String {
        self.op_seq += 1;
        format!("{prefix}:{}", self.op_seq)
    }

    /// Runs one full NEXUS-coordinated tick (B0..B7): EDICT -> ANIMUS -> ORACLE -> EDICT commit -> OMEN epoch.
    pub fn step(&mut self) -> Result<()> {
        let next_tick = self.world.tick() + 1;
        let tx_id = format!("tx:{next_tick}");
        self.coordinator.begin_tick(next_tick, &tx_id)?;
        self.coordinator.advance_barrier(Barrier::B1WorldPreDecision)?;

        // B2: Collect decisions for all 20 agents using ANIMUS beliefs/needs + ORACLE UtilityEvaluator
        self.coordinator.advance_barrier(Barrier::B2DecisionCollect)?;
        let mut chosen_cmds: Vec<(String, String, Intent, Option<(&'static str, i64)>)> = Vec::new();
        let obs_unrestricted = Observer::unrestricted("sim");

        for i in 1..=20usize {
            let pid = format!("person:{i}");
            let aid = format!("account:person:{i}");
            let (loc, hunger, fatigue, role) = {
                let ag = self.animus.agents.get_mut(&pid).unwrap();
                let h = (ag.needs.get("hunger").copied().unwrap_or(0) + 45).min(1000);
                let f = (ag.needs.get("fatigue").copied().unwrap_or(0) + 25).min(1000);
                ag.needs.insert("hunger".into(), h);
                ag.needs.insert("fatigue".into(), f);
                (ag.location.clone().unwrap_or_else(|| "place:capital".into()), h, f, ag.archetype.clone())
            };

            let food = self.world.state().accounts.get(&aid).map_or(0, |a| a.available(FOOD));
            let timber = self.world.state().accounts.get(&aid).map_or(0, |a| a.available(TIMBER));
            let ore = self.world.state().accounts.get(&aid).map_or(0, |a| a.available(ORE));
            let _ = self.animus.push_observation(Observation {
                recipient: pid.clone(),
                subject: aid.clone(),
                predicate: "food".into(),
                value: food.into(),
                tick: next_tick,
                source: "edict".into(),
                confidence: 1000,
                expiry_tick: None, evidence: nexus::Value::Null
            });

            // Build candidate actions from the 10 action types and score with ORACLE UtilityEvaluator
            let neighbors: Vec<&str> = ROUTES
                .iter()
                .filter_map(|(a, b, _)| if *a == loc { Some(*b) } else if *b == loc { Some(*a) } else { None })
                .collect();
            let dest = neighbors.get(((next_tick as usize) + i) % neighbors.len().max(1)).copied().unwrap_or("place:capital");

            let partner = format!("account:person:{}", (i % 20) + 1);
            let cands = vec![
                UtilityCandidate {
                    id: "consume_food".into(),
                    eligible: food >= 1 && hunger >= 450,
                    factors: BTreeMap::from([("hunger".into(), hunger + 200)]),
                    payload: Value::map([("account", s(&aid)), ("resource", s(FOOD)), ("quantity", 1.into())]),
                },
                UtilityCandidate {
                    id: "produce_food".into(),
                    eligible: loc == "place:granary" || loc == "place:forest",
                    factors: BTreeMap::from([("need".into(), if food < 3 { 750 } else { 320 })]),
                    payload: Value::map([("account", s(&aid)), ("resource", s(FOOD)), ("quantity", 3.into())]),
                },
                UtilityCandidate {
                    id: "produce_timber".into(),
                    eligible: role == "forester" && loc == "place:forest",
                    factors: BTreeMap::from([("work".into(), 520)]),
                    payload: Value::map([("account", s(&aid)), ("resource", s(TIMBER)), ("quantity", 2.into())]),
                },
                UtilityCandidate {
                    id: "produce_ore".into(),
                    eligible: role == "miner" && loc == "place:quarry",
                    factors: BTreeMap::from([("work".into(), 520)]),
                    payload: Value::map([("account", s(&aid)), ("resource", s(ORE)), ("quantity", 2.into())]),
                },
                UtilityCandidate {
                    id: "trade".into(),
                    eligible: (loc == "place:market" || loc == "place:capital") && (timber >= 1 || ore >= 1 || food >= 3),
                    factors: BTreeMap::from([("profit".into(), if role == "trader" { 620 } else { 420 })]),
                    payload: Value::map([
                        ("from", s(&aid)),
                        ("to", s(&partner)),
                        ("resource", s(if timber >= 1 { TIMBER } else if ore >= 1 { ORE } else { FOOD })),
                        ("quantity", 1.into()),
                    ]),
                },
                UtilityCandidate {
                    id: "travel".into(),
                    eligible: !neighbors.is_empty() && fatigue < 800,
                    factors: BTreeMap::from([("explore".into(), if food < 2 && dest == "place:granary" { 700 } else { 380 })]),
                    payload: Value::map([("individual", s(&pid)), ("place", s(dest))]),
                },
                UtilityCandidate {
                    id: "rest".into(),
                    eligible: true,
                    factors: BTreeMap::from([("recovery".into(), fatigue + 100)]),
                    payload: Value::map([("event_type", s("sim:agent_rested")), ("payload", Value::map([("agent", s(&pid))]))]),
                },
            ];

            let ranked = self.evaluator.evaluate(&cands, 16);
            let (action_name, _, params) = ranked.ranked.into_iter().next().unwrap();
            let (edict_cmd, need_sat) = match action_name.as_str() {
                "consume_food" => ("core:consume", Some(("hunger", 380))),
                "produce_food" | "produce_timber" | "produce_ore" => ("core:produce", None),
                "trade" => ("core:transfer", None),
                "travel" => ("core:relocate_individual", None),
                _ => ("core:emit", Some(("fatigue", 300))),
            };
            let op_id = self.next_op(&format!("act:{pid}"));
            let intent = cmd(&op_id, Some(&pid), edict_cmd, params);
            chosen_cmds.push((pid, action_name, intent, need_sat));
        }

        // B3: Submit intents to EDICT and commit tick
        self.coordinator.advance_barrier(Barrier::B3WorldCommit)?;
        for (_, _, intent, _) in &chosen_cmds {
            let _ = self.world.submit_command(intent)?;
        }
        self.world.step()?;
        self.coordinator.record_tx_decision(&tx_id, TxDecision::Committed);

        // B4: Deliver committed outcomes back to ANIMUS
        self.coordinator.advance_barrier(Barrier::B4DeliverEvents)?;
        for (pid, act_name, intent, need_sat) in chosen_cmds {
            let rec = self.world.command_status(&intent.operation_id)?;
            self.last_actions.insert(pid.clone(), format!("{act_name} ({})", rec.status.as_str()));
            if rec.status == Status::Completed {
                if let Some(loc) = self.world.state().rec("individuals", &pid).and_then(|r| r.get("place_id")).and_then(Value::as_str) {
                    if let Some(ag) = self.animus.agents.get_mut(&pid) {
                        ag.location = Some(loc.into());
                    }
                }
                if let Some((need, delta)) = need_sat {
                    let epoch = self.animus.fidelity.leases[&pid].epoch;
                    let _ = self.animus.submit_intent(ActionIntent {
                        intent_id: intent.operation_id.clone(),
                        agent_id: pid.clone(),
                        action_type: act_name,
                        parameters: Value::Null,
                        requested_tick: next_tick,
                        deadline_tick: Some(next_tick + 5),
                        expected_revisions: BTreeMap::new(),
                        idempotency_key: intent.operation_id.clone(),
                        execution_epoch: epoch,
                        status: IntentStatus::Proposed,
                        executor_id: "executor:default".into(),
                        progress: 0,
                        reservations: vec![],
                    });
                    let _ = self.animus.apply_outcome(ActionOutcome {
                        intent_id: intent.operation_id.clone(),
                        outcome_id: format!("out:{}", intent.operation_id),
                        status: IntentStatus::Committed,
                        completion_tick: next_tick,
                        effects: Value::map([("satisfy_need", s(need)), ("amount", delta.into())]),
                        event_refs: rec.event_refs,
                        reason_code: "OK".into(),
                    });
                }
            }
        }
        self.animus.step(next_tick, 64)?;

        // B5-B7: OMEN progression epoch against committed EDICT frontier
        self.coordinator.advance_barrier(Barrier::B5NarrativeEpoch)?;
        self.omen.process_epoch(&EdictWorldView(&self.world), 32)?;
        self.coordinator.advance_barrier(Barrier::B6RouteNarrative)?;
        self.coordinator.advance_barrier(Barrier::B7PublishHost)?;
        let _ = obs_unrestricted;
        Ok(())
    }

    /// Host intervention: emits a food shortage event to exercise `sim:shortage_crisis`.
    pub fn trigger_shortage(&mut self) -> Result<()> {
        let op = self.next_op("host:shortage");
        self.world.submit_command(&cmd(&op, None, "core:emit", Value::map([("event_type", s("sim:food_shortage"))])))?;
        self.step()
    }

    /// Host intervention: raises cross-faction trust to 750 to trigger `sim:faction_alliance`.
    pub fn boost_faction_trust(&mut self) -> Result<()> {
        let op = self.next_op("host:trust");
        self.world.submit_command(&cmd(&op, None, "core:set_dimension", Value::map([("from", s("person:1")), ("to", s("person:2")), ("dimension", s("trust")), ("value", 750.into())])))?;
        self.step()
    }

    /// Acknowledges all pending OMEN audience disclosures.
    pub fn acknowledge_all_disclosures(&mut self) -> Result<usize> {
        let pending = self.omen.read_pending_requests(Some("disclosure"));
        let count = pending.len();
        for req in pending {
            let cid = self.next_op("host:disc_ack");
            self.omen.submit_input(&cid, "core:acknowledge_disclosure", None, Value::map([("request_id", s(&req.request_id))]))?;
        }
        self.omen.process_epoch(&EdictWorldView(&self.world), 32)?;
        Ok(count)
    }

    /// Exports a NEXUS CoordinatedCheckpoint across EDICT, ANIMUS, and OMEN.
    pub fn export_coordinated_checkpoint(&self) -> String {
        let mut cp = CoordinatedCheckpoint::new("settlement_session", self.tick());
        cp.add_component(ComponentCheckpoint {
            instance_id: "edict:settlement".into(),
            engine_type: "edict".into(),
            engine_version: "0.1.0".into(),
            content_hash: self.world.content().manifest_hash(),
            state_hash: self.world.state_hash(),
            frontier: self.world.frontier(),
            unread_suffix_start: self.world.frontier().cursor,
            payload: self.world.export_checkpoint(),
        });
        cp.add_component(ComponentCheckpoint {
            instance_id: "animus:settlement".into(),
            engine_type: "animus".into(),
            engine_version: "0.1.0".into(),
            content_hash: "animus_v1".into(),
            state_hash: self.animus.state_hash(),
            frontier: Frontier { revision: Revision(format!("r{}", self.animus.tick())), cursor: 0, tick: self.animus.tick() },
            unread_suffix_start: 0,
            payload: self.animus.export_snapshot(),
        });
        cp.add_component(ComponentCheckpoint {
            instance_id: "omen:settlement".into(),
            engine_type: "omen".into(),
            engine_version: "0.1.0".into(),
            content_hash: self.omen.content.manifest_hash(),
            state_hash: self.omen.state_hash(),
            frontier: Frontier { revision: Revision(format!("r{}", self.omen.revision)), cursor: self.omen.world_cursor, tick: self.omen.tick },
            unread_suffix_start: self.omen.world_cursor,
            payload: self.omen.export_checkpoint(),
        });
        cp.encode()
    }

    /// Produces a complete read-only projection JSON for Godot 4.7.2 rendering and inspection.
    pub fn snapshot_json(&self) -> Value {
        let locations: Vec<Value> = LOCATIONS
            .iter()
            .map(|(id, name, x, y)| {
                let mut food = 0;
                let mut timber = 0;
                let mut ore = 0;
                let mut currency = 0;
                for i in 1..=20 {
                    let pid = format!("person:{i}");
                    if self.world.state().rec("individuals", &pid).and_then(|r| r.get("place_id")).and_then(Value::as_str) == Some(*id) {
                        if let Some(a) = self.world.state().accounts.get(&format!("account:{pid}")) {
                            food += a.balance(FOOD);
                            timber += a.balance(TIMBER);
                            ore += a.balance(ORE);
                            currency += a.balance(CURRENCY);
                        }
                    }
                }
                Value::map([
                    ("id", s(id)),
                    ("name", s(name)),
                    ("x", (*x).into()),
                    ("y", (*y).into()),
                    ("food", food.into()),
                    ("timber", timber.into()),
                    ("ore", ore.into()),
                    ("currency", currency.into()),
                ])
            })
            .collect();

        let routes: Vec<Value> = ROUTES
            .iter()
            .map(|(a, b, c)| Value::map([("from", s(a)), ("to", s(b)), ("cost", (*c).into())]))
            .collect();

        let agents: Vec<Value> = (1..=20)
            .map(|i| {
                let pid = format!("person:{i}");
                let aid = format!("account:{pid}");
                let (fid, fname) = FACTIONS[(i - 1) % 3];
                let ag = &self.animus.agents[&pid];
                let acct = &self.world.state().accounts[&aid];
                Value::map([
                    ("id", s(&pid)),
                    ("name", s(&format!("Agent {i}"))),
                    ("faction_id", s(fid)),
                    ("faction", s(fname)),
                    ("role", s(&ag.archetype)),
                    ("location", s(ag.location.as_deref().unwrap_or("place:capital"))),
                    ("hunger", ag.needs.get("hunger").copied().unwrap_or(0).into()),
                    ("fatigue", ag.needs.get("fatigue").copied().unwrap_or(0).into()),
                    ("food", acct.balance(FOOD).into()),
                    ("timber", acct.balance(TIMBER).into()),
                    ("ore", acct.balance(ORE).into()),
                    ("currency", acct.balance(CURRENCY).into()),
                    ("last_action", s(self.last_actions.get(&pid).map(String::as_str).unwrap_or("idle"))),
                ])
            })
            .collect();

        let view = EdictWorldView(&self.world);
        let graphs: Vec<Value> = self
            .graph_instances
            .iter()
            .map(|(gid, iid)| {
                let inst = &self.omen.instances[iid];
                let obs: Vec<Value> = inst
                    .obligations
                    .values()
                    .map(|o| Value::map([("id", s(&o.definition_id)), ("status", s(o.status.as_str()))]))
                    .collect();
                let assertions: Vec<Value> = inst.assertions.values().filter(|a| a.active).map(|a| s(&a.proposition)).collect();
                let mut explanations = Vec::new();
                if let Some(gdef) = self.omen.content.graphs.get(gid) {
                    for nid in gdef.nodes.keys() {
                        if let Ok(ex) = self.omen.explain_candidate(iid, nid, &view) {
                            let leaves: Vec<Value> = ex
                                .eval
                                .leaves
                                .iter()
                                .map(|l| s(&format!("{} = {}", l.predicate, l.value.as_str())))
                                .collect();
                            explanations.push(Value::map([
                                ("node_id", s(nid)),
                                ("status", s(&format!("{:?}", ex.status).to_lowercase())),
                                ("leaves", Value::List(leaves)),
                            ]));
                        }
                    }
                }
                Value::map([
                    ("graph_id", s(gid)),
                    ("instance_id", s(iid)),
                    ("status", s(inst.status.as_str())),
                    ("occurrences", (inst.occurrences.len() as i64).into()),
                    ("obligations", Value::List(obs)),
                    ("assertions", Value::List(assertions)),
                    ("explanations", Value::List(explanations)),
                ])
            })
            .collect();

        let pending_disclosures = self.omen.read_pending_requests(Some("disclosure")).len() as i64;
        let recent_events: Vec<Value> = self
            .world
            .events()
            .iter()
            .rev()
            .take(18)
            .map(|e| Value::map([("seq", (e.sequence as i64).into()), ("tick", e.tick.into()), ("type", s(&e.event_type))]))
            .collect();

        Value::map([
            ("tick", self.tick().into()),
            ("seed", (self.seed as i64).into()),
            ("pack_hash", s(&self.pack_hash)),
            ("edict_hash", s(&self.world.state_hash())),
            ("omen_hash", s(&self.omen.state_hash())),
            ("pending_disclosures", pending_disclosures.into()),
            ("locations", Value::List(locations)),
            ("routes", Value::List(routes)),
            ("agents", Value::List(agents)),
            ("graphs", Value::List(graphs)),
            ("events", Value::List(recent_events)),
        ])
    }
}
