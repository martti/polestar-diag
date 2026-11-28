# DTC Dictionary

Community-curated descriptions of Diagnostic Trouble Codes observed on the
Volvo CMA / Polestar 2 platform. Each code lives in its own YAML file
named after the code, organised by category prefix:

```
B/  - Body (chassis comfort & convenience systems)
C/  - Chassis (brakes, suspension, steering)
P/  - Powertrain (engine, transmission, EV drive)
U/  - Network / inter-module communication
```

## Contributing

The short version (details in `CONTRIBUTING.md`):

- **Use your own words.** Look things up wherever you like, then write
  what you understood.
- **Say where it came from.** A forum link, "personal diagnosis", a
  dealer visit, a standard: anything that lets others check.
- **Unsure? Ship a stub.** Leave `description: null` and jot what you
  know in `notes:`. A stub beats a guess.
- **Same code, different module?** Keep one file per code
  (e.g. `B/B171D57.yaml`) and put the differences under `ecu_specific:`.

## File format

```yaml
code: B171D57
category: B
default_ecu: CEM       # primary ECU that emits this code
title: |               # short summary, one line
  Short, one-line summary in your own words
description: |
  Longer-form explanation of what the code means, in your own words.
  May span multiple sentences.
sources:
  - "ISO 14229-1 Annex E"          # public standards
  - "https://polestar-forum.com/threads/12345"  # specific URL
  - "Personal diagnosis 2026-05"   # your own work
seen_on:
  - vin_redacted: "LPSVSE..."
    date: "2026-05-17"
    notes: "Persistent active code, no observable symptom"
license: "CC-BY-SA-4.0"
```

The dictionary is compiled into the binary by `crates/cma/build.rs`; there
is no runtime database. Only `title` and `description` are used so far
(`ecu_specific` is not read yet), and entries with both set to `null` are
skipped, so the standard-category fallback is shown for them.
