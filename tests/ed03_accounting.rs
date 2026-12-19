//! ED-03 across the authoritative world and an aggregate cohort (BA-CAR-001 ED-03.T1 to T3; EDICT 12.2, 29.1;
//! ANIMUS 12.2, addendum A10; NEXUS 7).
//!
//! Who holds what (rule 2: one owner for each kind of state). The quantities are EDICT's: each member's own account
//! while the members are individuals, and the cohort's account (an account of the institution that stands for the
//! cohort in the world) while they are aggregate. Membership is EDICT's too (`core:add_member`); obligations owed in
//! the world are EDICT's commitments. ANIMUS holds the actors' representation (the `Individual` or `Aggregate`
//! profile, the execution lease) and, while aggregate, the cohort's ledger: who the members are, what each brought in
//! (the quantities of one transition, BA-CAR-001 decisions: "A cohort holds at most the quantities of one transition
//! and returns them through commands"), the assignments each is committed to, and a protected member's attributes.
//!
//! A change of representation is one transition with two parts, done here as a host does it through each part's
//! public surface: the figures are read from the world through the contract at its frontier; ANIMUS contracts (or
//! expands) the actors; the quantities move in one atomic multi-leg `core:transfer`; and if the world refuses the
//! transfer, ANIMUS is restored whole from the snapshot taken before (ANIMUS AN-11: all or nothing), so neither part
//! is left in the new representation. No engine calls another: this file is the only place both are present (D7).

use animus::fidelity::AggregationPolicy;
use animus::kernel::{AnimusKernel, KernelConfig};
use animus::types::{AgentRecord, FidelityProfile};
use edict::{Content, ResourceDef, World, WorldConfig};
use nexus::{Advance, Intent, Observer, Provider, Receipt, Status, Value};
use std::collections::{BTreeMap, BTreeSet};

const RESOURCES: [&str; 2] = ["example:grain", "example:coin"];
const COHORT: &str = "cohort:north";
const COHORT_ACCOUNT: &str = "acct:north";
const MEMBERS: [&str; 4] = ["person:1", "person:2", "person:3", "person:4"];
/// What each member holds at the start, grain and coin.
const START: [(i64, i64); 4] = [(6, 10), (5, 0), (0, 7), (3, 3)];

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

fn account(member: &str) -> String {
    format!("acct:{member}")
}

fn leg(from: &str, to: &str, resource: &str, quantity: i64) -> Value {
    Value::map([("from", s(from)), ("to", s(to)), ("resource", s(resource)), ("quantity", quantity.into())])
}

/// One world tick through the contract (`nexus::Advance`), as a composition's B3 asks for it.
fn tick(world: &mut World) {
    let next = world.tick() + 1;
    Advance::advance_to(world, next, 1_000).unwrap();
}

/// The world: four people, each with an account, members of the institution that stands for the cohort, which has an
/// account of its own (owned by the cohort's entity); a market account; and a commitment person:2 owes person:3 (accepted).
fn world() -> World {
    let mut content = Content::new();
    for r in RESOURCES {
        let mut def = ResourceDef::new(r).unwrap();
        def.conserved = true;
        content.add_resource_def(def).unwrap();
    }
    let mut w = World::create(WorldConfig::new("ed03", 7), content).unwrap();
    let mut n = 0;
    let mut submit = |w: &mut World, ty: &str, p: Value| {
        n += 1;
        let r = Provider::submit(w, &cmd(&format!("setup:{n}"), ty, p)).unwrap();
        assert_eq!(r.status, Status::Queued, "{r:?}");
    };
    submit(&mut w, "core:create_institution", Value::map([("id", s("institution:north")), ("name", s("North"))]));
    // The cohort as the world holds it: an entity that owns the cohort's account.
    submit(&mut w, "core:create_entity", Value::map([("id", s(COHORT)), ("type", s("example:cohort"))]));
    submit(&mut w, "core:create_account", Value::map([("id", s(COHORT_ACCOUNT)), ("owner", s(COHORT))]));
    submit(&mut w, "core:create_entity", Value::map([("id", s("market:1")), ("type", s("example:market"))]));
    submit(&mut w, "core:create_account", Value::map([("id", s("acct:market")), ("owner", s("market:1"))]));
    for (m, (grain, coin)) in MEMBERS.iter().zip(START) {
        submit(&mut w, "core:create_individual", Value::map([("id", s(m)), ("display_name", s(m))]));
        submit(&mut w, "core:create_account", Value::map([("id", s(&account(m))), ("owner", s(m))]));
        submit(&mut w, "core:add_member", Value::map([("institution", s("institution:north")), ("individual", s(m))]));
        for (r, q) in RESOURCES.iter().zip([grain, coin]) {
            if q > 0 {
                submit(&mut w, "core:produce", Value::map([("account", s(&account(m))), ("resource", s(r)), ("quantity", q.into())]));
            }
        }
    }
    submit(&mut w, "core:create_commitment", Value::map([("id", s("commitment:debt")), ("debtor", s("person:2")), ("creditor", s("person:3")), ("resource", s("example:coin")), ("quantity", 2.into())]));
    tick(&mut w);
    for i in 1..=n {
        let r = Provider::status(&w, &format!("setup:{i}")).unwrap();
        assert_eq!(r.status, Status::Completed, "{r:?}");
    }
    let r = Provider::submit(&mut w, &cmd("setup:accept", "core:transition_commitment", Value::map([("commitment", s("commitment:debt")), ("to", s("accepted"))]))).unwrap();
    assert_eq!(r.status, Status::Queued);
    tick(&mut w);
    w.check_invariants().unwrap();
    w
}

/// The agency: one actor for each member, person:1 committed to an assignment of the cohort's institution, and
/// holding a preference the protected guard must keep.
fn kernel() -> AnimusKernel {
    use animus::agency::{AssignmentRecord, AssignmentStatus, CollectiveAgent};
    let mut k = AnimusKernel::new(KernelConfig::new("animus:ed03", 3));
    k.start().unwrap();
    for m in MEMBERS {
        let mut a = AgentRecord::new(m, "villager");
        if m == "person:1" {
            a.preferences.insert("caution".into(), 300);
            a.capabilities.insert("watch".into());
        }
        k.create_agent(a).unwrap();
    }
    let mut c = CollectiveAgent::new("collective:north");
    c.members = MEMBERS.iter().map(|m| m.to_string()).collect();
    c.delegated_scopes.insert("watch".into());
    c.assignment_scope = "watch".into();
    k.register_collective(c).unwrap();
    let id = k
        .propose_assignment(AssignmentRecord {
            assignment_id: String::new(),
            issuer_id: "collective:north".into(),
            recipient_id: "person:1".into(),
            activity_def_id: "example:keep_watch".into(),
            scope: "watch".into(),
            priority_class: 5,
            deadline_tick: None,
            compulsory: false,
            status: AssignmentStatus::Proposed,
            cause: "the north's watch".into(),
        })
        .unwrap();
    // The recipient answers for itself (A5.2): it accepts.
    k.respond_assignment(&id, true, "ACCEPTED").unwrap();
    k.step(1, 100).unwrap();
    assert_eq!(k.assignments[&id].status, AssignmentStatus::Active, "person:1 is committed to the watch");
    assert!(k.intents.is_empty(), "and has no action under way");
    k
}

fn assignment_of(k: &AnimusKernel, member: &str) -> Vec<String> {
    use animus::agency::AssignmentStatus;
    k.assignments.values().filter(|a| a.recipient_id == member && a.status == AssignmentStatus::Active).map(|a| a.assignment_id.clone()).collect()
}

/// The members' quantities as the world answers for them through the contract, at one frontier.
fn holdings(world: &World, members: &[&str]) -> (nexus::Frontier, BTreeMap<String, BTreeMap<String, i64>>) {
    let provider: &dyn Provider = world;
    let frontier = provider.get_frontier(nexus::journal::WORLD).unwrap();
    let host = Observer::unrestricted("host");
    let mut out = BTreeMap::new();
    for m in members {
        let mut q = BTreeMap::new();
        for r in RESOURCES {
            let page = provider.query_at(Some(&frontier), &Value::map([("kind", s("balance")), ("account", s(&account(m))), ("resource", s(r))]), &host).unwrap();
            q.insert(r.to_string(), page.items[0].get("balance").and_then(Value::as_int).unwrap());
        }
        out.insert(m.to_string(), q);
    }
    (frontier, out)
}

/// What a refused transition left: the world's receipt, and the agency restored whole.
#[derive(Debug)]
struct Aborted {
    receipt: Option<Receipt>,
    refused_by_agency: Option<nexus::NexusError>,
}

/// Contracts `members` into the cohort: ANIMUS's ledger takes the figures the world gave, then one atomic transfer
/// moves them into the cohort's account. A refusal by either part leaves both as they were.
fn contract(world: &mut World, k: &mut AnimusKernel, op: &str, members: &[&str], protected: &[&str], queued_first: &[Intent]) -> Result<Receipt, Aborted> {
    let (_frontier, held) = holdings(world, members);
    let before = k.export_snapshot();
    if let Err(e) = k.contract_cohort(COHORT, &held, AggregationPolicy::ExactPreservation, protected.iter().map(|p| p.to_string()).collect(), "executor:cohort") {
        return Err(Aborted { receipt: None, refused_by_agency: Some(e) });
    }
    let legs: Vec<Value> = held.iter().flat_map(|(m, q)| q.iter().filter(|(_, v)| **v > 0).map(move |(r, v)| leg(&account(m), COHORT_ACCOUNT, r, *v))).collect();
    finish(world, k, op, legs, before, queued_first, &[])
}

/// Expands the cohort: ANIMUS gives back each member's allocation, then one atomic transfer moves it out of the
/// cohort's account. A refusal by the world restores ANIMUS to the aggregate representation it had.
fn expand(world: &mut World, k: &mut AnimusKernel, op: &str, queued_first: &[Intent], queued_after: &[Intent]) -> Result<Receipt, Aborted> {
    let before = k.export_snapshot();
    let allocations = k.expand_cohort(COHORT, 0, "executor:town").map_err(|e| Aborted { receipt: None, refused_by_agency: Some(e) })?;
    let legs: Vec<Value> = allocations.iter().flat_map(|(m, q, _)| q.iter().filter(|(_, v)| **v > 0).map(move |(r, v)| leg(COHORT_ACCOUNT, &account(m), r, *v))).collect();
    finish(world, k, op, legs, before, queued_first, queued_after)
}

/// Submits the transition's transfer between the claims queued ahead of it and those queued after it, all for the
/// same world tick, and runs that tick.
fn finish(world: &mut World, k: &mut AnimusKernel, op: &str, legs: Vec<Value>, before: Value, queued_first: &[Intent], queued_after: &[Intent]) -> Result<Receipt, Aborted> {
    for claim in queued_first {
        assert_eq!(Provider::submit(world, claim).unwrap().status, Status::Queued);
    }
    let r = Provider::submit(world, &cmd(op, "core:transfer", Value::map([("legs", Value::List(legs))]))).unwrap();
    assert_eq!(r.status, Status::Queued, "{r:?}");
    for claim in queued_after {
        assert_eq!(Provider::submit(world, claim).unwrap().status, Status::Queued);
    }
    tick(world);
    let receipt = Provider::status(world, op).unwrap();
    if receipt.status == Status::Completed {
        return Ok(receipt);
    }
    k.restore_snapshot(&before).unwrap();
    Err(Aborted { receipt: Some(receipt), refused_by_agency: None })
}

fn balance(world: &World, acct: &str, r: &str) -> i64 {
    world.state().balance(acct, r)
}

fn total(world: &World, r: &str) -> i64 {
    world.state().accounts.iter().map(|a| world.state().balance(&world.state().name(a.id), r)).sum()
}

fn members_of(world: &World) -> BTreeSet<String> {
    world
        .state()
        .recs("memberships")
        .filter(|(_, m)| m.get("institution") == Some(&s("institution:north")) && m.get("active").map_or(true, |a| a == &Value::Bool(true)))
        .filter_map(|(_, m)| m.get("individual").and_then(Value::as_str).map(str::to_string))
        .collect()
}

/// ED-03.T1 at a committed boundary: the world's ledger reconciles (EDICT's own check, produced minus consumed for
/// each conserved resource), the authoritative total is the declared one, and each representation agrees with it:
/// while aggregate, the cohort's account holds exactly what the ledger says the cohort holds and the members' own
/// accounts hold none of it; while individual, the cohort's account is empty. Every actor is in exactly one
/// representation; the members are the world's members, once each; the world's commitment and ANIMUS's assignment
/// are there, once each.
fn reconcile(world: &World, k: &AnimusKernel, totals: &BTreeMap<&str, i64>, at: &str) {
    world.check_invariants().unwrap_or_else(|e| panic!("{at}: {e}"));
    for r in RESOURCES {
        assert_eq!(total(world, r), totals[r], "{at}: the authoritative total of {r}");
    }
    let in_cohort: BTreeSet<String> = k.fidelity.cohorts.values().flat_map(|c| c.member_ids.iter().cloned()).collect();
    for m in MEMBERS {
        let aggregate = k.agents[m].fidelity == FidelityProfile::Aggregate;
        assert_eq!(aggregate, in_cohort.contains(m), "{at}: {m} is in exactly one representation");
    }
    assert_eq!(k.fidelity.cohorts.values().map(|c| c.member_ids.len()).sum::<usize>(), in_cohort.len(), "{at}: no member is in two cohorts");
    match k.fidelity.cohorts.get(COHORT) {
        Some(c) => {
            assert_eq!(c.member_ids.iter().cloned().collect::<BTreeSet<_>>(), members_of(world), "{at}: the cohort's members are the world's");
            for r in RESOURCES {
                assert_eq!(balance(world, COHORT_ACCOUNT, r), c.conserved_totals.get(r).copied().unwrap_or(0), "{at}: the cohort's account holds the ledger's {r}");
                for m in &c.member_ids {
                    assert_eq!(balance(world, &account(m), r), 0, "{at}: {m} holds {r} while aggregate");
                }
            }
            assert_eq!(c.member_obligations.get("person:1").cloned().unwrap_or_default(), assignment_of(k, "person:1"), "{at}: the ledger keeps person:1's obligation");
        }
        None => {
            for r in RESOURCES {
                assert_eq!(balance(world, COHORT_ACCOUNT, r), 0, "{at}: the cohort's account is empty while the members are individuals");
            }
        }
    }
    assert_eq!(members_of(world).len(), MEMBERS.len(), "{at}: members neither lost nor duplicated");
    let debts: Vec<_> = world.state().recs("commitments").filter(|(id, _)| *id == "commitment:debt").collect();
    assert_eq!(debts.len(), 1, "{at}");
    assert_eq!((debts[0].1.get("status"), debts[0].1.get("debtor")), (Some(&s("accepted")), Some(&s("person:2"))), "{at}: the commitment is open and still person:2's");
    assert_eq!(assignment_of(k, "person:1").len(), 1, "{at}: person:1's assignment, once");
}

fn declared(world: &World) -> BTreeMap<&'static str, i64> {
    RESOURCES.iter().map(|r| (*r, total(world, r))).collect()
}

// ------------------------------------------------------------------------------------------------------ ED-03.T1, T2

/// ED-03.T1: "Aggregate and individual quantities reconcile to the authoritative total at every committed boundary."
/// ED-03.T2: "Repeated changes of representation do not duplicate or lose resources, members or obligations."
///
/// Three cycles of contraction and expansion, the members trading among themselves in between so each cycle moves
/// different figures. At every committed boundary (after every world tick) the world and the cohort reconcile; after
/// each expansion every member holds exactly what the world held for it before the contraction, the protected
/// member keeps its attributes, and the obligations are the same ones.
#[test]
fn ed03_t1_t2_repeated_changes_of_representation_reconcile_at_every_boundary_and_lose_or_duplicate_nothing() {
    let mut w = world();
    let mut k = kernel();
    let totals = declared(&w);
    assert_eq!(totals, BTreeMap::from([("example:grain", 14), ("example:coin", 20)]));
    let obligation = assignment_of(&k, "person:1");
    reconcile(&w, &k, &totals, "start");
    let mut epoch = k.fidelity.leases.current("person:1").map_or(0, |l| l.epoch);

    for cycle in 0..3 {
        let (_, before) = holdings(&w, &MEMBERS);
        let events = w.events().len();
        let receipt = contract(&mut w, &mut k, &format!("contract:{cycle}"), &MEMBERS, &["person:1"], &[]).unwrap();
        reconcile(&w, &k, &totals, &format!("cycle {cycle}, contracted"));
        // The transfer moved exactly the figures the ledger took, in one commit.
        let moved: i64 = w.events()[events..].iter().filter(|e| e.event_type == "resource.transferred").map(|e| e.payload.get("quantity").and_then(Value::as_int).unwrap()).sum();
        let held: i64 = before.values().flat_map(|q| q.values()).sum();
        assert_eq!(moved, held, "cycle {cycle}: the world moved what the ledger holds");
        assert!(receipt.event_refs.len() >= 1);
        let cohort = &k.fidelity.cohorts[COHORT];
        assert_eq!(cohort.retained_allocations, before, "cycle {cycle}: the ledger is the world's figures");
        assert_eq!(cohort.protected_attributes["person:1"]["preferences"], Value::map([("caution", 300.into())]));
        assert!(MEMBERS.iter().all(|m| k.agents[*m].fidelity == FidelityProfile::Aggregate));
        let lease = k.fidelity.leases.current("person:1").unwrap();
        assert!(lease.epoch > epoch && lease.holder == "executor:cohort", "cycle {cycle}: one new lease, the cohort's executor's");
        epoch = lease.epoch;

        expand(&mut w, &mut k, &format!("expand:{cycle}"), &[], &[]).unwrap();
        reconcile(&w, &k, &totals, &format!("cycle {cycle}, expanded"));
        let (_, after) = holdings(&w, &MEMBERS);
        assert_eq!(after, before, "cycle {cycle}: every member holds exactly what it held before the contraction");
        assert!(k.fidelity.cohorts.is_empty() && MEMBERS.iter().all(|m| k.agents[*m].fidelity == FidelityProfile::Individual));
        assert_eq!(k.agents["person:1"].preferences.get("caution"), Some(&300), "cycle {cycle}: the protected member's attributes");
        assert_eq!(assignment_of(&k, "person:1"), obligation, "cycle {cycle}: the same obligation, not a second one");
        let lease = k.fidelity.leases.current("person:1").unwrap();
        assert!(lease.epoch > epoch && lease.holder == "executor:town");
        epoch = lease.epoch;

        // Between cycles the members trade as individuals, so the next cycle moves other figures.
        let trade = cmd(&format!("trade:{cycle}"), "core:transfer", Value::map([("legs", Value::List(vec![leg(&account("person:1"), &account("person:3"), "example:grain", 2), leg(&account("person:3"), &account("person:1"), "example:coin", 1)]))]));
        assert_eq!(Provider::submit(&mut w, &trade).unwrap().status, Status::Queued);
        tick(&mut w);
        assert_eq!(Provider::status(&w, &trade.operation_id).unwrap().status, Status::Completed);
        reconcile(&w, &k, &totals, &format!("cycle {cycle}, traded"));
    }
    let (_, end) = holdings(&w, &MEMBERS);
    assert_eq!(end["person:1"], BTreeMap::from([("example:coin".to_string(), 13), ("example:grain".to_string(), 0)]), "three trades of 2 grain for 1 coin");
    assert_eq!(end["person:3"], BTreeMap::from([("example:coin".to_string(), 4), ("example:grain".to_string(), 6)]));
    let changes: Vec<String> = k.filter_events(Some("person:1"), Some(animus::vocabulary::event::FIDELITY_CHANGED)).iter().map(|e| e.reason_code.clone()).collect();
    assert_eq!(changes, ["contracted", "expanded"].repeat(3));
}

// ------------------------------------------------------------------------------------------------------ ED-03.T3

/// ED-03.T3: "Concurrent claims cannot spend the same resource twice. An aborted transition leaves the previous
/// representation valid."
///
/// - A member's own claim lands in the same tick as the contraction, ahead of it: the contraction's transfer finds
///   less than the ledger took and is refused whole; ANIMUS is restored; the individual representation stands, and
///   the next contraction, on fresh figures, goes through.
/// - A member claimed by a second cohort while in the first: ANIMUS refuses it, and nothing reaches the world.
/// - The expansion and a second expansion (a host retry under another operation id) in one tick: the first empties
///   the cohort's account, the second is refused whole and nothing is paid twice; the same operation id again is
///   answered from its receipt.
/// - A cohort claim on the cohort's account ahead of an expansion in the same tick: the expansion is refused and
///   ANIMUS goes back to the aggregate representation it had, its ledger whole.
/// - A member with an action under way cannot be contracted: refused by ANIMUS, nothing reaches the world.
#[test]
fn ed03_t3_concurrent_claims_cannot_spend_twice_and_an_aborted_transition_leaves_the_previous_representation_valid() {
    let mut w = world();
    let mut k = kernel();
    let totals = declared(&w);

    // A claim ahead of the contraction: person:2 sends 3 of its 5 grain to the market in the same tick.
    let k_before = k.state_hash();
    let w_events = w.events().len();
    let claim = cmd("claim:p2", "core:transfer", Value::map([("from", s(&account("person:2"))), ("to", s("acct:market")), ("resource", s("example:grain")), ("quantity", 3.into())]));
    let aborted = contract(&mut w, &mut k, "contract:race", &MEMBERS, &["person:1"], &[claim]).unwrap_err();
    let receipt = aborted.receipt.expect("the world answered");
    assert_eq!(receipt.status, Status::Failed, "{receipt:?}");
    assert_eq!(Provider::status(&w, "claim:p2").unwrap().status, Status::Completed, "the claim that came first was honoured");
    assert_eq!(w.events()[w_events..].iter().filter(|e| e.event_type == "resource.transferred").count(), 1, "only the claim's transfer: no leg of the contraction committed");
    assert_eq!(k.state_hash(), k_before, "the agency is as it was before the transition");
    assert!(k.fidelity.cohorts.is_empty() && MEMBERS.iter().all(|m| k.agents[*m].fidelity == FidelityProfile::Individual));
    assert_eq!((balance(&w, &account("person:2"), "example:grain"), balance(&w, "acct:market", "example:grain"), balance(&w, COHORT_ACCOUNT, "example:grain")), (2, 3, 0));
    reconcile(&w, &k, &totals, "after the refused contraction");
    // On fresh figures the contraction goes through.
    contract(&mut w, &mut k, "contract:fresh", &MEMBERS, &["person:1"], &[]).unwrap();
    reconcile(&w, &k, &totals, "contracted");
    assert_eq!(k.fidelity.cohorts[COHORT].retained_allocations["person:2"]["example:grain"], 2);

    // A second cohort claiming a member of the first: refused by ANIMUS, nothing submitted.
    let log = w.command_log().len();
    let hash = k.state_hash();
    let err = k.contract_cohort("cohort:south", &BTreeMap::from([("person:3".to_string(), BTreeMap::from([("example:grain".to_string(), 1)]))]), AggregationPolicy::ExactPreservation, BTreeSet::new(), "executor:south").unwrap_err();
    assert!(err.message.contains("already aggregate"), "{err:?}");
    assert_eq!((k.state_hash(), w.command_log().len()), (hash, log));

    // Two expansions in one tick: the first pays out, the retry under another id finds nothing to pay and is refused
    // whole; the same id again is its receipt.
    let ledger = k.fidelity.cohorts[COHORT].clone();
    let retry_legs: Vec<Value> = ledger.retained_allocations.iter().flat_map(|(m, q)| q.iter().filter(|(_, v)| **v > 0).map(move |(r, v)| leg(COHORT_ACCOUNT, &account(m), r, *v))).collect();
    let retry = cmd("expand:retry", "core:transfer", Value::map([("legs", Value::List(retry_legs))]));
    let first = expand(&mut w, &mut k, "expand:1", &[], &[retry]).unwrap();
    assert_eq!(first.status, Status::Completed);
    let r = Provider::status(&w, "expand:retry").unwrap();
    assert_eq!(r.status, Status::Failed, "a second payout of the same quantities in the same tick: {r:?}");
    let again = Provider::submit(&mut w, &cmd("expand:1", "core:transfer", Value::map([("legs", Value::List(ledger.retained_allocations.iter().flat_map(|(m, q)| q.iter().filter(|(_, v)| **v > 0).map(move |(r, v)| leg(COHORT_ACCOUNT, &account(m), r, *v))).collect()))]))).unwrap();
    assert_eq!((again.status, again.operation_id.as_str()), (Status::Completed, "expand:1"), "the same operation is answered from its receipt");
    tick(&mut w);
    reconcile(&w, &k, &totals, "expanded once");
    let (_, held) = holdings(&w, &MEMBERS);
    assert_eq!(held, ledger.retained_allocations, "each member was paid once");

    // Concurrent claims in one tick against the cohort's account: the cohort's own spend ahead of the expansion.
    contract(&mut w, &mut k, "contract:again", &MEMBERS, &["person:1"], &[]).unwrap();
    reconcile(&w, &k, &totals, "contracted again");
    let aggregate_hash = k.state_hash();
    let ledger = k.fidelity.cohorts[COHORT].clone();
    let spend = cmd("cohort:spend", "core:transfer", Value::map([("from", s(COHORT_ACCOUNT)), ("to", s("acct:market")), ("resource", s("example:coin")), ("quantity", 1.into())]));
    let aborted = expand(&mut w, &mut k, "expand:race", &[spend], &[]).unwrap_err();
    assert_eq!(aborted.receipt.unwrap().status, Status::Failed);
    assert_eq!(Provider::status(&w, "cohort:spend").unwrap().status, Status::Completed);
    assert_eq!(k.state_hash(), aggregate_hash, "the aborted expansion left the aggregate representation as it was");
    assert_eq!(k.fidelity.cohorts[COHORT], ledger, "the ledger is whole");
    assert!(MEMBERS.iter().all(|m| k.agents[*m].fidelity == FidelityProfile::Aggregate));
    for m in MEMBERS {
        for r in RESOURCES {
            assert_eq!(balance(&w, &account(m), r), 0, "no leg of the refused expansion was paid to {m}");
        }
    }
    let coin_in_cohort: i64 = ledger.conserved_totals["example:coin"];
    assert_eq!(balance(&w, COHORT_ACCOUNT, "example:coin"), coin_in_cohort - 1, "the cohort's spend, and nothing else, left its account");
    w.check_invariants().unwrap();
    for r in RESOURCES {
        assert_eq!(total(&w, r), totals[r], "the authoritative total of {r}");
    }

    // A member with an action under way: refused by ANIMUS before anything reaches the world.
    let mut k2 = kernel();
    let mut w2 = world();
    let epoch = k2.fidelity.leases.current("person:4").map_or(0, |l| l.epoch);
    k2.submit_intent(animus::types::ActionIntent {
        intent_id: "intent:p4".into(),
        agent_id: "person:4".into(),
        action_type: "example:haul".into(),
        parameters: Value::Null,
        requested_tick: 1,
        deadline_tick: None,
        expected_revisions: BTreeMap::new(),
        idempotency_key: "intent:p4".into(),
        execution_epoch: epoch,
        status: animus::types::IntentStatus::Proposed,
        executor_id: "executor:default".into(),
        progress: 0,
        reservations: vec![],
    })
    .unwrap();
    let (hash, log) = (k2.state_hash(), w2.command_log().len());
    let aborted = contract(&mut w2, &mut k2, "contract:busy", &MEMBERS, &[], &[]).unwrap_err();
    assert!(aborted.receipt.is_none() && aborted.refused_by_agency.unwrap().message.contains("person:4 has an action under way"));
    assert_eq!((k2.state_hash(), w2.command_log().len()), (hash, log), "nothing changed in either part");
    reconcile(&w2, &k2, &declared(&w2), "refused by the agency");
}
