# BlackAxiom Settlement

**What it is for.** One reference simulation that runs all the engines together. It is an example of use, not the limit of what the engines model. How the packages divide the work: [BlackAxiom architecture](https://github.com/barnstorm/blackaxiom-nexus/blob/main/ARCHITECTURE.md).

Headless integrated reference simulation combining all six BlackAxiom packages (`NEXUS` + `EDICT` + `ORACLE` + `ANIMUS` + `OMEN` + `SCRIBE`):

- **20** autonomous agents (`ANIMUS` + `ORACLE` Utility AI)
- **3** factions (`Merchants Guild`, `Foresters Collective`, `Quarry Syndicate`)
- **8** connected settlement locations (`Capital`, `Market`, `Granary`, `Forest`, `Quarry`, `Riverport`, `Outpost`, `Crossroads`)
- **4** conserved resources (`sim:food`, `sim:timber`, `sim:ore`, `sim:currency`)
- **10** action types
- **3** SCRIBE-compiled OMEN progression graphs (`sim:shortage_crisis`, `sim:trade_charter`, `sim:faction_alliance`)

## Build & Test

```powershell
# Run deterministic 5-engine integration test + .cngb hot-load verification
cargo test

# Build release library
cargo build --release
```

Used directly in-process by `blackaxiom-godot` (`BlackAxiomSettlement` GDExtension) for `blackaxiom-game`.
