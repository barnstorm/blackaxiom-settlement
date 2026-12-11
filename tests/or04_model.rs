//! OR-04 end to end with a real world (BA-CAR-001 OR-04.T1 to T3; ORACLE spec 15, 15.1; EDICT Addendum 01 E10.2,
//! E8). ORACLE's `ProviderModel` is built by `HypotheticalModel::from_permitted` from an EDICT world it reaches only
//! through `&dyn nexus::Provider`, an `Observer::scoped` and the world's current `Frontier`: ORACLE links NEXUS and
//! never EDICT (AGENTS.md rule 1), and this composition is the only place both are present (D7).
//!
//! The fixture: a camp whose strength everyone may read, a camp whose reserve only the staff may read (the fact
//! definition's `visibility`), and a mine whose yield the world draws from its own random stream every second tick,
//! so that "the world's random stream is unchanged" is a statement about a stream that moves.

use edict::{World, WorldPackage};
use nexus::{json, ErrorCode, Frontier, Observer, Provider, Tick, Value};
use oracle::algorithms::mcts_search;
use oracle::model::{Assumptions, FactChange, FactKey, FactPredicate, HypotheticalModel, ProviderAction, ProviderModel};

const OWN: (&str, &str) = ("camp:a", "example:strength");
const THEIRS: (&str, &str) = ("camp:b", "example:reserve");

fn s(x: &str) -> Value {
    x.into()
}

fn package(reserve: i64) -> String {
    r#"{
  "format": "edict.world_package",
  "format_version": 1,
  "package_id": "example:camps",
  "version": "0.1.0",
  "world": {"world_id": "camps", "seed": 41, "profile": "persistent_society"},
  "content": {
    "resources": ["example:ore"],
    "rules": [
      {"id": "example:dig", "trigger": {"scheduled": {"every": 2}},
       "effects": [{"type": "core:produce", "args": {"account": "account:mine", "resource": "example:ore",
                    "quantity": {"op": "add", "args": [1, {"rand": {"stream": "dig", "bound": 6}}]}}}]}
    ]
  },
  "initial_records": {
    "entities": [{"id": "mine:1", "type": "example:mine"}],
    "accounts": [{"id": "account:mine", "owner": "mine:1"}],
    "fact_definitions": [
      {"predicate": "example:strength", "cardinality": "one"},
      {"predicate": "example:reserve", "cardinality": "one", "visibility": "example:staff"}
    ],
    "facts": [
      {"id": "fact:strength", "subject": "camp:a", "predicate": "example:strength", "value": 7},
      {"id": "fact:reserve", "subject": "camp:b", "predicate": "example:reserve", "value": RESERVE}
    ]
  },
  "setup": []
}"#
    .replace("RESERVE", &reserve.to_string())
}

/// The world at tick 3, its mine having drawn once.
fn world(reserve: i64) -> World {
    let mut w = WorldPackage::from_value(&json::parse(&package(reserve)).unwrap()).unwrap().instantiate(false).unwrap();
    w.advance_to(3, None).unwrap();
    assert!(w.state().rng.get("dig").map_or(0, |r| r.draws) > 0, "the world's own stream has drawn");
    w
}

/// Everything of the world that a hypothetical evaluation must not touch: tick, revision, state hash, journal
/// hash and length, every random stream (state and draws), receipts, command log and the identifier counter.
type Fingerprint = (Tick, String, String, String, usize, Vec<(String, u64, u64)>, usize, usize, u64);

fn fingerprint(w: &World) -> Fingerprint {
    let streams = w.state().rng.iter().map(|(k, r)| (k.clone(), r.state, r.draws)).collect();
    (w.tick(), w.revision(), w.state_hash(), w.journal_hash(), w.events().len(), streams, w.state().receipts.len(), w.command_log().len(), w.state().next_id)
}

fn scout() -> Observer {
    Observer::scoped("person:scout", &[])
}

fn staff() -> Observer {
    Observer::scoped("person:quartermaster", &["example:staff"])
}

fn add(id: &str, (subject, predicate): (&str, &str), delta: i64, min: Option<i64>, max: Option<i64>) -> ProviderAction {
    ProviderAction { id: id.into(), subject: subject.into(), predicate: predicate.into(), change: FactChange::Add { delta, min, max } }
}

/// Drill and rest raise the camp's strength (capped at 12); a sortie spends 3 of it and may not take it below 0.
fn drills(seed: u64) -> Assumptions {
    Assumptions::new(seed)
        .with_version("drill:1")
        .with_action(add("drill", OWN, 2, None, Some(12)))
        .with_action(add("rest", OWN, 1, None, Some(12)))
        .with_action(add("sortie", OWN, -3, Some(0), None))
        .with_objective(OWN.0, OWN.1)
        .with_max_steps(3)
}

/// The model is built through the trait's `from_permitted`, the name the criterion uses.
fn build(provider: &dyn Provider, observer: &Observer, frontier: &Frontier, assumptions: &Assumptions) -> nexus::Result<ProviderModel> {
    <ProviderModel as HypotheticalModel>::from_permitted(provider, observer, frontier, assumptions)
}

fn action<'a>(m: &ProviderModel, id: &str) -> ProviderAction {
    m.enumerate_actions(16).into_iter().find(|a| a.id == id).unwrap_or_else(|| panic!("{id} is not offered"))
}

// ------------------------------------------------------------------------------------------------------ OR-04.T1

/// OR-04.T1: "A caller can evaluate a sequence of hypothetical actions against a model derived from permitted
/// facts." The model is built from EDICT's world through the contract at its current frontier; a sequence of
/// actions is applied, evaluated, rejected where it breaks the model's limit, undone, and searched by MCTS; EDICT
/// is not changed by any of it.
#[test]
fn or04_t1_a_sequence_of_hypothetical_actions_is_evaluated_against_a_model_built_from_an_edict_world() {
    let w = world(4);
    let before = fingerprint(&w);
    let provider: &dyn Provider = &w;
    let frontier = provider.get_frontier(nexus::journal::WORLD).unwrap();
    assert_eq!(frontier, w.frontier(), "the world's current frontier");

    let mut model = build(provider, &staff(), &frontier, &drills(5)).unwrap();
    // Derived from permitted facts: the values the world holds, at the frontier it was read at, under the version.
    assert_eq!(model.fact(OWN.0, OWN.1), Some(&Value::Int(7)));
    assert_eq!(model.fact(THEIRS.0, THEIRS.1), Some(&Value::Int(4)), "the staff may read the reserve");
    assert_eq!(model.source_frontier(), &frontier);
    assert_eq!((model.version(), model.describe_model().version.as_str()), ("drill:1", "drill:1"));
    let seen = model.observe(0);
    assert_eq!(seen.get("source_frontier").and_then(|f| f.get("tick")), Some(&Value::Int(3)));
    assert_eq!(seen.get("observer"), Some(&s("person:quartermaster")));
    assert_eq!(model.evaluate(0), 7_000);

    // The sequence drill, drill, rest: 7 -> 9 -> 11 -> 12, the cap holding at the last step; each step evaluated.
    let h0 = model.hash();
    let mut scores = Vec::new();
    for id in ["drill", "drill", "rest"] {
        let a = action(&model, id);
        model.apply(&a).unwrap();
        scores.push(model.evaluate(0));
    }
    assert_eq!(scores, vec![9_000, 11_000, 12_000]);
    assert!(model.is_terminal(), "three steps is the declared horizon");
    assert_eq!(model.terminal_result(), Some(Value::Int(12_000)));
    assert!(model.enumerate_actions(16).is_empty(), "nothing is offered past the horizon");

    // Undo walks the sequence back to the root.
    for expected in [11_000, 9_000, 7_000] {
        model.undo().unwrap();
        assert_eq!(model.evaluate(0), expected);
    }
    assert_eq!(model.hash(), h0);

    // A sequence the model's limit refuses: two sorties take 7 to 1, and the third would go below 0. The refused
    // step leaves the model as it was.
    let mut line = model.fork("sorties");
    let sortie = action(&line, "sortie");
    line.apply(&sortie).unwrap();
    line.apply(&sortie).unwrap();
    assert_eq!(line.evaluate(0), 1_000);
    let h = line.hash();
    assert_eq!(line.apply(&sortie).unwrap_err().code, ErrorCode::PreconditionFailed);
    assert_eq!(line.hash(), h, "a refused action changed the model");
    assert_eq!(model.hash(), h0, "a fork's sequence changed its parent");

    // A search over the model picks the action whose line scores best, and leaves the root as it was.
    let found = mcts_search(&model, 5, 64);
    assert_eq!(found.best_action.as_ref().map(|a| a.id.as_str()), Some("drill"), "{found:?}");
    assert_eq!(model.hash(), h0);

    // None of it reached the world.
    assert_eq!(fingerprint(&w), before, "a hypothetical evaluation changed the world");
}

/// The camps world with `camp:a` holding two current facts of one predicate, `example:holds` "axe" and "rope".
/// `cardinality` is what the fact definition declares: `None` leaves it to EDICT's default (`many`).
fn world_with_two_holds(cardinality: Option<&str>) -> World {
    let definition = match cardinality {
        Some(c) => format!(r#"{{"predicate": "example:holds", "cardinality": "{c}"}}"#),
        None => r#"{"predicate": "example:holds"}"#.to_string(),
    };
    let text = package(4)
        .replace(r#""fact_definitions": ["#, &format!(r#""fact_definitions": [{definition}, "#))
        .replace(
            r#""facts": ["#,
            r#""facts": [
      {"id": "fact:holds:axe", "subject": "camp:a", "predicate": "example:holds", "value": "axe"},
      {"id": "fact:holds:rope", "subject": "camp:a", "predicate": "example:holds", "value": "rope"},"#,
        );
    let mut w = WorldPackage::from_value(&json::parse(&text).unwrap()).unwrap().instantiate(false).unwrap();
    w.advance_to(3, None).unwrap();
    w
}

/// OR-04.T1 where a subject holds several facts of one predicate: "A caller can evaluate a sequence of hypothetical
/// actions against a model derived from permitted facts." EDICT lets `camp:a` hold two live `example:holds` facts
/// (cardinality many, EDICT's default and declared) and serves both through `SharedQuery::Facts` at one address
/// (subject and predicate, no arguments). The model built through `&dyn nexus::Provider` holds both; a sequence of
/// actions naming one by the value it holds (`FactPredicate::holding`) changes that one only; an action that does not
/// say which, or names a value not held, is refused and changes nothing; undo returns to the root; the world is
/// untouched.
#[test]
fn or04_t1_a_subject_holding_two_facts_of_one_predicate_is_modelled_and_an_action_changes_only_the_one_it_names() {
    const HOLDS: (&str, &str) = ("camp:a", "example:holds");
    for cardinality in [None, Some("many")] {
        let w = world_with_two_holds(cardinality);
        let before = fingerprint(&w);
        let provider: &dyn Provider = &w;
        let frontier = provider.get_frontier(nexus::journal::WORLD).unwrap();

        // What the world serves for camp:a / example:holds at this frontier: two facts at one address.
        let query = nexus::SharedQuery::Facts { subject: Some(HOLDS.0.into()), predicate: Some(HOLDS.1.into()) };
        let served: Vec<nexus::Fact> =
            provider.query_at(Some(&frontier), &query.to_value(), &scout()).unwrap().items.iter().map(|i| nexus::Fact::from_value(i).unwrap()).collect();
        let mut values: Vec<&Value> = served.iter().map(|f| &f.value).collect();
        values.sort();
        assert_eq!(values, vec![&s("axe"), &s("rope")], "{cardinality:?}: the world serves both facts");
        let address = served[0].arguments.clone();
        assert!(served.iter().all(|f| f.arguments == address), "{cardinality:?}: both facts are served at one address");

        // An action names the fact it changes by the address and the value that fact holds.
        let trade = |id: &str, from: &str, to: &str| ProviderAction {
            id: id.into(),
            subject: HOLDS.0.into(),
            predicate: FactPredicate::with_arguments(HOLDS.1, address.clone()).holding(s(from)),
            change: FactChange::Set(s(to)),
        };
        let unnamed = ProviderAction {
            id: "unnamed".into(),
            subject: HOLDS.0.into(),
            predicate: FactPredicate::with_arguments(HOLDS.1, address.clone()),
            change: FactChange::Set(s("net")),
        };
        let assumptions = Assumptions::new(9)
            .with_version("holds:1")
            .with_action(trade("knife", "axe", "knife"))
            .with_action(trade("saw", "knife", "saw"))
            .with_action(trade("lamp", "lamp", "oil"))
            .with_action(unnamed)
            .with_objective(OWN.0, OWN.1)
            .with_max_steps(2);

        // The model holds both facts, and the others the scout may read.
        let mut model = build(provider, &scout(), &frontier, &assumptions).unwrap_or_else(|e| panic!("{cardinality:?}: {e:?}"));
        let held = |m: &ProviderModel| -> Vec<Value> { m.facts_at(HOLDS.0, HOLDS.1, &address).into_iter().cloned().collect() };
        assert_eq!(held(&model), vec![s("axe"), s("rope")], "{cardinality:?}: the model holds both facts");
        assert_eq!(model.fact(OWN.0, OWN.1), Some(&Value::Int(7)), "the other facts are there too");
        let label = FactKey::new(HOLDS.0, HOLDS.1, &address).label();
        assert_eq!(
            model.observe(0).get("multi_valued_facts").and_then(|m| m.get(&label)).cloned(),
            Some(Value::List(vec![s("axe"), s("rope")])),
            "{cardinality:?}: the model's observation lists both"
        );

        // The sequence knife, saw changes the axe fact alone; the rope fact and the strength are untouched.
        let h0 = model.hash();
        for (id, now) in [("knife", "knife"), ("saw", "saw")] {
            let a = action(&model, id);
            model.apply(&a).unwrap();
            let mut expected = vec![s(now), s("rope")];
            expected.sort();
            assert_eq!(held(&model), expected, "{cardinality:?}: after {id} only the named fact changed");
            assert_eq!(model.fact(OWN.0, OWN.1), Some(&Value::Int(7)));
        }
        assert!(model.is_terminal());

        // Undo walks the sequence back to the root.
        model.undo().unwrap();
        assert_eq!(held(&model), vec![s("knife"), s("rope")]);
        model.undo().unwrap();
        assert_eq!(model.hash(), h0);
        assert_eq!(held(&model), vec![s("axe"), s("rope")]);

        // An action that does not say which of the two facts it changes, or names a value neither holds, is refused
        // and changes nothing.
        let e = model.apply(&action(&model, "unnamed")).unwrap_err();
        assert_eq!(e.code, ErrorCode::InvalidSchema, "{cardinality:?}: {e:?}");
        let e = model.apply(&action(&model, "lamp")).unwrap_err();
        assert_eq!(e.code, ErrorCode::UnknownReference, "{cardinality:?}: {e:?}");
        assert_eq!(model.hash(), h0, "{cardinality:?}: a refused action changed the model");

        // None of it reached the world, which still serves both facts as before.
        assert_eq!(fingerprint(&w), before, "{cardinality:?}: a hypothetical evaluation changed the world");
        let again: Vec<Value> = provider.query_at(Some(&frontier), &query.to_value(), &scout()).unwrap().items;
        assert_eq!(again, served.iter().map(|f| f.to_value()).collect::<Vec<_>>());
    }
}

// ------------------------------------------------------------------------------------------------------ OR-04.T2

/// OR-04.T2: "Hidden authoritative facts do not enter the model unless the observer is authorized to receive them.
/// Unknown facts use explicit assumptions or sampling." EDICT's reserve is visible to `example:staff` only. The
/// scout's model does not hold it, and holds the same thing whatever the reserve is (noninterference); the
/// scout's model has it only as a sample from the declared pool, drawn from the model's own stream; without a
/// declared pool, an action or an objective that needs it is refused. The staff's model holds the world's value
/// and never samples it.
#[test]
fn or04_t2_a_hidden_edict_fact_enters_the_model_only_for_an_authorized_observer_and_unknowns_only_by_assumption() {
    let w = world(4);
    let before = fingerprint(&w);
    let frontier = w.frontier();
    let pool = vec![Value::Int(2), Value::Int(4), Value::Int(6), Value::Int(8)];
    let raid = add("raid", THEIRS, -2, Some(0), None);
    let assumed = |seed: u64| Assumptions::new(seed).with_unknown_pool(THEIRS.0, THEIRS.1, pool.clone()).with_action(raid.clone()).with_objective(OWN.0, OWN.1);

    // The scout: the hidden fact is absent; the readable one is there.
    let mut sm = build(&w, &scout(), &frontier, &assumed(11)).unwrap();
    assert_eq!(sm.fact(OWN.0, OWN.1), Some(&Value::Int(7)));
    assert_eq!(sm.fact(THEIRS.0, THEIRS.1), None, "the reserve entered the scout's model");
    let facts = sm.observe(0).get("facts").cloned().unwrap();
    assert!(facts.get("camp:a.example:strength").is_some() && facts.get("camp:b.example:reserve").is_none(), "{facts:?}");
    // ... and the unknown is a sample from the declared assumption, not the world's value.
    let supposed = sm.sampled_unknown(THEIRS.0, THEIRS.1).cloned().expect("the declared unknown is sampled");
    assert!(pool.contains(&supposed), "{supposed:?}");
    assert_eq!(sm.effective_value(THEIRS.0, THEIRS.1), Some(&supposed));
    let hyp = sm.observe(0).get("hypothetical_unknowns").cloned().unwrap();
    assert_eq!(hyp.get("camp:b.example:reserve"), Some(&supposed), "a sample is marked hypothetical");
    assert_eq!(sm.rng.draws, 1, "the root drew once, from the model's own stream");

    // Noninterference: a world that differs in the concealed reserve alone gives the scout the same model and the
    // same samples.
    let other = world(8);
    let mut twin = build(&other, &scout(), &other.frontier(), &assumed(11)).unwrap();
    assert_eq!(twin.hash(), sm.hash(), "the scout's model depends on a value the scout may not read");
    let (a, b) = (sm.sample().unwrap(), twin.sample().unwrap());
    assert_eq!(a, b);
    assert_eq!(a.get("hypothetical"), Some(&Value::Bool(true)));
    assert_eq!(sm.rng.draws, 2, "sampling advances the model's stream");
    // The same seed reproduces the same supposition; the stream is the model's.
    assert_eq!(build(&w, &scout(), &frontier, &assumed(11)).unwrap().sampled_unknown(THEIRS.0, THEIRS.1), Some(&supposed));
    // A hypothetical raid works on the supposed reserve.
    let s0 = sm.effective_value(THEIRS.0, THEIRS.1).and_then(Value::as_int).unwrap();
    let r = action(&sm, "raid");
    if s0 >= 2 {
        sm.apply(&r).unwrap();
        assert_eq!(sm.effective_value(THEIRS.0, THEIRS.1), Some(&Value::Int(s0 - 2)));
    } else {
        assert_eq!(sm.apply(&r).unwrap_err().code, ErrorCode::PreconditionFailed);
    }

    // With no assumption declared, the scout's model has no value for the reserve: an action on it, or an objective
    // over it, is refused rather than read as zero.
    let bare = Assumptions::new(11).with_action(raid.clone()).with_objective(OWN.0, OWN.1);
    let mut blind = build(&w, &scout(), &frontier, &bare).unwrap();
    assert_eq!(blind.effective_value(THEIRS.0, THEIRS.1), None);
    assert_eq!(blind.apply(&action(&blind, "raid")).unwrap_err().code, ErrorCode::UnknownReference);
    let over_theirs = Assumptions::new(11).with_objective(THEIRS.0, THEIRS.1);
    assert_eq!(build(&w, &scout(), &frontier, &over_theirs).unwrap_err().code, ErrorCode::UnknownReference);

    // The staff: the world's value, never a sample, and a model that differs with the world's value.
    let mut fm = build(&w, &staff(), &frontier, &assumed(11)).unwrap();
    assert_eq!(fm.fact(THEIRS.0, THEIRS.1), Some(&Value::Int(4)));
    assert_eq!(fm.sampled_unknown(THEIRS.0, THEIRS.1), None, "what the observer may read is not sampled");
    assert_eq!(fm.rng.draws, 0);
    fm.sample().unwrap();
    assert_eq!(fm.sampled_unknown(THEIRS.0, THEIRS.1), None);
    assert_eq!(fm.rng.draws, 0, "nothing was unknown, nothing was drawn");
    let fm8 = build(&other, &staff(), &other.frontier(), &assumed(11)).unwrap();
    assert_eq!(fm8.fact(THEIRS.0, THEIRS.1), Some(&Value::Int(8)));
    assert_ne!(fm8.hash(), fm.hash());

    assert_eq!(fingerprint(&w), before, "building and sampling models changed the world");
}

// ------------------------------------------------------------------------------------------------------ OR-04.T3

/// OR-04.T3: "Branch evaluation and disposal do not alter the authoritative state, its event log or its random
/// stream. The adapter detects an obsolete source frontier." Evaluation (forks, samples, a search) and release
/// leave EDICT's state hash, revision, journal (hash and length) and every random stream as they were, and the
/// world then runs exactly as a twin that never had a model. When the world moves on, the model knows its frontier
/// is obsolete; a frontier the world still holds is answered as it was then; and a frontier the world's history no
/// longer contains (it was restored to an earlier checkpoint and took another path) is refused with `STALE_CURSOR`.
#[test]
fn or04_t3_evaluation_and_disposal_leave_edict_unchanged_and_an_obsolete_frontier_is_detected() {
    let mut w = world(4);
    let mut twin = world(4);
    let checkpoint = w.export_checkpoint();
    let before = fingerprint(&w);
    assert_eq!(fingerprint(&twin), before);
    let frontier = w.frontier();
    let assumptions = drills(3).with_unknown_pool(THEIRS.0, THEIRS.1, vec![Value::Int(1), Value::Int(9)]);

    // Evaluate: a search, forks with their own samples and sequences, then release.
    let mut model = build(&w, &scout(), &frontier, &assumptions).unwrap();
    assert!(!model.is_stale(&w).unwrap());
    let found = mcts_search(&model, 3, 48);
    assert!(found.best_action.is_some());
    for tag in ["a", "b", "c"] {
        let mut child = model.fork(tag);
        child.sample().unwrap();
        let d = action(&child, "drill");
        child.apply(&d).unwrap();
        child.release();
        assert!(child.is_released() && child.enumerate_actions(4).is_empty());
    }
    model.sample().unwrap();
    assert!(model.rng.draws >= 2, "the model drew from its own stream");
    model.release();
    assert!(model.is_released());
    assert_eq!(model.apply(&add("drill", OWN, 2, None, Some(12))).unwrap_err().code, ErrorCode::InvalidTransition, "a released model takes nothing");
    assert_eq!(fingerprint(&w), before, "evaluation and disposal altered the world");

    // The world goes on exactly as one that never had a model: same state, journal and streams tick by tick.
    let grow = |id: &str| nexus::Intent {
        operation_id: id.into(),
        issuer_id: "host".into(),
        actor_ref: None,
        action_type: "core:update_fact".into(),
        schema_version: 1,
        effective_tick: None,
        expected_revisions: Default::default(),
        execution_epoch: None,
        parameters: Value::map([("fact", s("fact:strength")), ("value", 9.into())]),
    };
    let model = build(&w, &scout(), &frontier, &assumptions).unwrap();
    for x in [&mut w, &mut twin] {
        x.submit_command(&grow("host:grow")).unwrap();
        x.advance_to(6, None).unwrap();
    }
    assert_eq!(fingerprint(&w), fingerprint(&twin), "the world diverged from a twin that never had a model");
    assert_eq!(w.state().accounts["account:mine"].balance("example:ore"), twin.state().accounts["account:mine"].balance("example:ore"));

    // The source frontier is obsolete now, and the model says so.
    assert!(model.is_stale(&w).unwrap(), "a model built at tick 3 did not detect that the world moved to tick 6");
    // A model at the world's new frontier reads the new value; one at the old frontier reads the world as it was
    // then (the world still holds that frontier), and equals the model first built there.
    let now = build(&w, &scout(), &w.frontier(), &assumptions).unwrap();
    assert_eq!(now.fact(OWN.0, OWN.1), Some(&Value::Int(9)));
    assert!(!now.is_stale(&w).unwrap());
    let then = build(&w, &scout(), &frontier, &assumptions).unwrap();
    assert_eq!((then.fact(OWN.0, OWN.1), then.source_frontier().tick), (Some(&Value::Int(7)), 3));
    assert_eq!(then.hash(), model.hash());

    // A frontier ahead of what the world has reached is not answered.
    let ahead = Frontier { tick: 40, ..w.frontier() };
    assert!(build(&w, &scout(), &ahead, &assumptions).is_err(), "a frontier the world has not reached was answered");

    // The world restored to its tick-3 checkpoint takes another path: two commits at tick 4 where the first path
    // had none. The frontier of tick 5 on the first path is not in this history: STALE_CURSOR.
    let mut first = world(4);
    first.advance_to(5, None).unwrap();
    let f5 = first.frontier();
    let at5 = build(&first, &scout(), &f5, &assumptions).unwrap();
    let mut restored = World::restore(w.config().clone(), w.content().clone(), &checkpoint).unwrap();
    assert_eq!(restored.frontier(), frontier, "the checkpoint is the world at tick 3");
    for id in ["host:other:1", "host:other:2"] {
        let mut i = grow(id);
        i.parameters = Value::map([("fact", s("fact:strength")), ("value", if id.ends_with('1') { 2 } else { 3 }.into())]);
        restored.submit_command(&i).unwrap();
    }
    restored.advance_to(6, None).unwrap();
    assert!(at5.is_stale(&restored).unwrap());
    let err = build(&restored, &scout(), &f5, &assumptions).unwrap_err();
    assert_eq!(err.code, ErrorCode::StaleCursor, "{err:?}");
    // The same frontier on the history that holds it is answered.
    assert_eq!(build(&first, &scout(), &f5, &assumptions).unwrap().hash(), at5.hash());
}
