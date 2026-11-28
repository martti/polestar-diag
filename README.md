# polestar-diag

Open-source read-only diagnostics for Polestar 2 and Volvo CMA-platform
vehicles over DoIP/UDS. Connects via Ethernet (OBD-II to Ethernet adapter)
and reads battery health, vehicle info, and trouble codes — no proprietary
tooling, no license gates.

![Battery](docs/screenshots/battery.png)
![ECU map](docs/screenshots/map.png)
![Live monitoring](docs/screenshots/live.png)
![Build info](docs/screenshots/build.png)

## What it does

- **Battery report** — HV SoH, SoC, pack voltage, cell voltages, 12V
  battery, coolant temps, quiescent current stats, temperature histogram
- **Vehicle info** — VIN, part numbers, odometer, key position, uptime
- **DTC scan** — probe all 43 ECUs, read and decode trouble codes
  (SAE J2012 format with status-byte decoding)
- **DID sweep** — scan arbitrary DID ranges on any ECU to discover data
- **Live monitoring** — poll drivetrain, battery, and thermal PIDs in
  real time (CLI logger with CSV output)
- **GUI** — native egui desktop app with Polestar-styled dark theme

## Quick start

```sh
# GUI (connects to car or runs in demo mode)
cargo run -p polestar-diag-gui

# CLI — read battery from car on the network
cargo run -p polestar-diag-cli -- battery --discover

# CLI — scan all ECUs for trouble codes
cargo run -p polestar-diag-cli -- scan --discover

# CLI — decode a DTC offline
cargo run -p polestar-diag-cli -- show 0x1A01 97 1D 57 2F
```

## Workspace

```
crates/
  uds-dtc/     DTC decoding (pure logic, no I/O)
  cma/         Polestar 2 platform data (ECU map, DID catalogue, decoders)
  transport/   DoIP framing, UDS services, TCP connection, mock replay
  cli/         Command-line tool
  gui/         Native desktop GUI (egui/eframe)
```

## Hardware

You need an **OBD-II to Ethernet (ENET) cable** — the same type used for
BMW coding. Any cable sold as "BMW ENET" or "ENET cable for ISTA/E-Sys"
works. It's a simple OBD-II to RJ45 adapter with no active electronics.

Plug the OBD-II end into the car's diagnostic port (under the dashboard,
driver side) and the RJ45 end into your computer. The car assigns a
link-local IP (169.254.x.x) automatically — no configuration needed.

For example [this](https://speedxperts.com/product/bmw-enet-cable-ethernet-for-ista-e-sys-bimmercode/) works.

## Requirements

- Rust 1.95+
- Ethernet connection to the car (DoIP, port 13400)

## Running tests

```sh
cargo test
```

## License

MPL-2.0
