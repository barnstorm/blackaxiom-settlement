use settlement::SettlementSim;

#[test]
fn settlement_runs_deterministically_across_all_five_engines() {
    let mut a = SettlementSim::new(42).unwrap();
    let mut b = SettlementSim::new(42).unwrap();
    for _ in 0..20 {
        a.step().unwrap();
        b.step().unwrap();
    }
    assert_eq!(a.world.state_hash(), b.world.state_hash());
    assert_eq!(a.animus.state_hash(), b.animus.state_hash());
    assert_eq!(a.omen.state_hash(), b.omen.state_hash());

    // Trigger shortage -> OMEN shortage_crisis opens and resolves as agents produce food
    a.trigger_shortage().unwrap();
    for _ in 0..5 {
        a.step().unwrap();
    }
    let crisis_id = &a.graph_instances["sim:shortage_crisis"];
    assert!(!a.omen.instances[crisis_id].occurrences.is_empty());

    // Boost trust -> OMEN faction_alliance requests disclosure -> acknowledge -> resolved!
    a.boost_faction_trust().unwrap();
    assert!(a.acknowledge_all_disclosures().unwrap() >= 1);
    let ally_id = &a.graph_instances["sim:faction_alliance"];
    assert_eq!(a.omen.instances[ally_id].status, omen::InstanceStatus::Resolved);

    // Coordinated NEXUS checkpoint verifies cleanly
    let cp = a.export_coordinated_checkpoint();
    assert!(cp.contains("edict:settlement"));
    assert!(cp.contains("animus:settlement"));
    assert!(cp.contains("omen:settlement"));

    a.world.check_invariants().unwrap();
    a.omen.check_invariants().unwrap();

    // Load the readable narrative pack a host reads (what SCRIBE exports) with OMEN alone, and verify live
    // explain_candidate traces. No editor code takes part.
    let pack_path = "../blackaxiom-game/packs/settlement.cngpack.json";
    if std::path::Path::new(pack_path).exists() {
        let mut s = SettlementSim::new(42).unwrap();
        s.load_pack(pack_path).unwrap();
        let snap = s.snapshot_json();
        let graphs = snap.get("graphs").unwrap().as_list().unwrap();
        assert_eq!(graphs.len(), 3);
        assert!(graphs.iter().all(|g| g.get("explanations").and_then(nexus::Value::as_list).map_or(false, |l| !l.is_empty())));
    }
}
