//! Persistent line-delimited JSON bridge for Godot 4.7.2 (reads stdin, writes stdout).

use nexus::{json, Value};
use settlement::SettlementSim;
use std::io::{self, BufRead, Write};

fn main() {
    let mut sim = SettlementSim::new(42).expect("failed to initialize settlement simulation");
    let stdin = io::stdin();
    let mut stdout = io::stdout();

    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let reply = match json::parse(trimmed) {
            Ok(req) => {
                let cmd = req.get("cmd").and_then(Value::as_str).unwrap_or("");
                match cmd {
                    "state" => sim.snapshot_json(),
                    "step" => {
                        let n = req.get("n").and_then(Value::as_int).unwrap_or(1).clamp(1, 100);
                        let mut ok = Ok(());
                        for _ in 0..n {
                            if let Err(e) = sim.step() {
                                ok = Err(e);
                                break;
                            }
                        }
                        match ok {
                            Ok(()) => sim.snapshot_json(),
                            Err(e) => Value::map([("error", e.message.as_str().into())]),
                        }
                    }
                    "trigger_shortage" => match sim.trigger_shortage() {
                        Ok(()) => sim.snapshot_json(),
                        Err(e) => Value::map([("error", e.message.as_str().into())]),
                    },
                    "boost_trust" => match sim.boost_faction_trust() {
                        Ok(()) => sim.snapshot_json(),
                        Err(e) => Value::map([("error", e.message.as_str().into())]),
                    },
                    "ack_disclosures" => match sim.acknowledge_all_disclosures() {
                        Ok(_) => sim.snapshot_json(),
                        Err(e) => Value::map([("error", e.message.as_str().into())]),
                    },
                    "checkpoint" => {
                        let cp = sim.export_coordinated_checkpoint();
                        Value::map([("ok", true.into()), ("checkpoint_bytes", (cp.len() as i64).into()), ("tick", sim.tick().into())])
                    }
                    "reset" => {
                        let seed = req.get("seed").and_then(Value::as_int).unwrap_or(42) as u64;
                        match SettlementSim::new(seed) {
                            Ok(s) => {
                                sim = s;
                                sim.snapshot_json()
                            }
                            Err(e) => Value::map([("error", e.message.as_str().into())]),
                        }
                    }
                    "quit" => {
                        let _ = writeln!(stdout, "{{\"ok\":true,\"quit\":true}}");
                        let _ = stdout.flush();
                        break;
                    }
                    other => Value::map([("error", format!("unknown cmd {other:?}").as_str().into())]),
                }
            }
            Err(e) => Value::map([("error", e.message.as_str().into())]),
        };
        let _ = writeln!(stdout, "{}", json::encode(&reply));
        let _ = stdout.flush();
    }
}
