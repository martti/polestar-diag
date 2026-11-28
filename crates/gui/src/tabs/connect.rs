use eframe::egui;
use std::sync::mpsc::Sender;

use crate::linklocal::{self, CableState, NetworkService};
use crate::theme;
use crate::worker::{Command, FoundVehicle};

/// What the last network scan found, for the connect screen.
pub struct ScanView<'a> {
    /// Vehicles from the last scan; `None` before the first one.
    pub found: Option<&'a [FoundVehicle]>,
    /// A scan is running.
    pub scanning: bool,
    /// Set to true when the user stops the running scan.
    pub stop: &'a mut bool,
    /// Check the computer's wired ports and show what's in the way (off in
    /// demo mode).
    pub check_cable: bool,
    /// The worker's log: status changes and raw errors, oldest first.
    pub log: &'a [String],
    /// New log lines from this frame (cable check results), for the caller
    /// to add to the log.
    pub new_log: &'a mut Vec<String>,
}

/// Draw the connect screen: scan the network and pick a vehicle, or connect
/// to the IP in `ip_input`, sending the request on `tx`. On Linux, also
/// offers to set up a link-local address when the cable has none. `status`
/// is the current status line.
pub fn show(
    ui: &mut egui::Ui,
    tx: &Sender<Command>,
    ip_input: &mut String,
    status: &str,
    scan: ScanView<'_>,
) {
    // The cards can be taller than the window.
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| screen(ui, tx, ip_input, status, scan));
}

/// The connect screen's content, inside the scroll area.
fn screen(
    ui: &mut egui::Ui,
    tx: &Sender<Command>,
    ip_input: &mut String,
    status: &str,
    scan: ScanView<'_>,
) {
    ui.add_space(56.0);

    let max_width = 700.0;
    let left_margin = ((ui.available_width() - max_width) / 2.0).max(40.0);

    egui::Frame::new()
        .inner_margin(egui::Margin {
            left: left_margin as i8,
            right: 32,
            top: 0,
            bottom: 0,
        })
        .show(ui, |ui| {
            // Large editorial headline — "Connect to vehicle"
            // Design: 72px, weight 300, letter-spacing -.03em
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    egui::RichText::new("Connect to ")
                        .font(egui::FontId::proportional(64.0))
                        .color(theme::TEXT),
                );
                ui.label(
                    egui::RichText::new("vehicle")
                        .font(egui::FontId::proportional(64.0))
                        .color(theme::ORANGE),
                );
            });
            ui.add_space(18.0);

            // Subtitle — design: 16px, color text-2, line-height 1.6
            ui.label(
                egui::RichText::new(
                    "Plug the OBD interface, switch the car to accessory mode, then scan\n\
                     the diagnostic network and pick the car — or enter the gateway address manually.",
                )
                .font(egui::FontId::proportional(16.0))
                .color(theme::TEXT_2),
            );
            ui.add_space(48.0);

            // Action cards stacked vertically
            let card_width = 560.0_f32.min(ui.available_width());

            // Auto-discover card
            let mut scan_started = false;
            egui::Frame::new()
                .fill(theme::SURFACE)
                .stroke(egui::Stroke::new(1.0_f32, theme::LINE_SOFT))
                .inner_margin(egui::Margin::symmetric(32, 28))
                .show(ui, |ui| {
                    ui.set_width(card_width);
                    theme::section_header(ui, "AUTO-DISCOVER");
                    ui.horizontal(|ui| {
                        let label = if scan.scanning { "Scanning…" } else { "Scan network" };
                        let clicked = ui
                            .add_enabled_ui(!scan.scanning, |ui| {
                                theme::accent_button_with_icon(ui, label, Some(theme::icon_search))
                            })
                            .inner
                            .clicked();
                        if clicked {
                            let _ = tx.send(Command::Discover);
                            scan_started = true;
                        }
                        if scan.scanning {
                            ui.add_space(8.0);
                            if theme::ghost_button(ui, "Stop").clicked() {
                                *scan.stop = true;
                            }
                        }
                        ui.add_space(16.0);
                        ui.label(theme::mono_dim("DoIP · 169.254/16"));
                    });
                    if let Some(found) = scan.found {
                        ui.add_space(16.0);
                        found_vehicles(ui, tx, found);
                    }
                    // In this card, next to the buttons that cause it, so a
                    // connect error isn't scrolled out of sight.
                    if !status.is_empty() {
                        ui.add_space(16.0);
                        status_line(ui, status);
                    }
                });

            let (state, service) = if scan.check_cable {
                cable_state(ui, scan.new_log)
            } else {
                (CableState::Fine, NetworkService::Other)
            };
            let watch = watch_cable(ui, &state, scan_started);
            let ready_hidden = matches!(state, CableState::Ready { .. }) && watch.ready_dismissed;
            if state != CableState::Fine && !ready_hidden {
                ui.add_space(1.0);
            }
            match state {
                CableState::Ready { label, address } => {
                    if !ready_hidden {
                        ready_card(ui, &label, address, card_width);
                    }
                }
                CableState::NeedsAddress(iface) => {
                    link_local_card(ui, tx, &iface, service, card_width);
                }
                CableState::NoAdapter => info_card(
                    ui,
                    "NO ETHERNET ADAPTER",
                    "No wired Ethernet port was found. Plug the diagnostic cable into the \
                     computer's Ethernet port or into a USB Ethernet adapter; Wi-Fi can't reach \
                     the car.",
                    None,
                    card_width,
                ),
                CableState::OtherNetwork(names) => info_card(
                    ui,
                    "ETHERNET IN USE",
                    &format!(
                        "{} is connected to another network (it got an ordinary address from \
                         it), not to the car. Plug the diagnostic cable into it instead, or use \
                         a second Ethernet port or USB adapter. In a virtual machine, pass the \
                         USB adapter through to the guest.",
                        names.join(", ")
                    ),
                    None,
                    card_width,
                ),
                CableState::NoLink(names) => no_link_card(ui, &names[0], card_width),
                CableState::Waiting(label) => {
                    let waited = watch.waiting.map_or(0.0, |(_, since)| now(ui) - since);
                    waiting_card(ui, &label, waited, card_width);
                }
                CableState::FixedAddress(label) => {
                    let help = linklocal::fixed_address_help(&label);
                    let (steps, command) = match help.split_once("\n\n") {
                        Some((steps, command)) => (steps.to_string(), Some(command.to_string())),
                        None => (help, None),
                    };
                    info_card(
                        ui,
                        "FIXED IP ADDRESS",
                        &format!(
                            "{label} has a fixed IP address, so it never gets the 169.254.x.x \
                             address the car talks to. If this is the port to the car, set it \
                             back to automatic: {steps}"
                        ),
                        command.as_deref(),
                        card_width,
                    );
                }
                CableState::NotSetUp(label) => info_card(
                    ui,
                    "ADAPTER NOT SET UP",
                    &format!(
                        "{label} is connected, but macOS isn't using it (it isn't set up or is \
                         turned off in the network settings), so it gets no address. {}",
                        linklocal::not_set_up_help(&label)
                    ),
                    None,
                    card_width,
                ),
                CableState::Fine => {}
            }

            ui.add_space(1.0);

            // Manual address card
            egui::Frame::new()
                .fill(theme::SURFACE)
                .stroke(egui::Stroke::new(1.0_f32, theme::LINE_SOFT))
                .inner_margin(egui::Margin::symmetric(32, 28))
                .show(ui, |ui| {
                    ui.set_width(card_width);
                    theme::section_header(ui, "MANUAL ADDRESS");

                    ui.label(
                        egui::RichText::new("GATEWAY IP")
                            .font(egui::FontId::proportional(12.0))
                            .color(theme::TEXT_2),
                    );
                    ui.add_space(4.0);
                    theme::underline_input(ui, ip_input, "169.254.4.10", card_width - 64.0);
                    ui.add_space(12.0);

                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 24.0;
                        meta_pair(ui, "Port", "13400");
                        meta_pair(ui, "Protocol", "DoIP / UDS");
                        meta_pair(ui, "Timeout", "2000 ms");
                    });
                    ui.add_space(20.0);

                    if theme::ghost_button_with_icon(ui, "Connect manually", Some(theme::icon_plug))
                        .clicked()
                        && !ip_input.is_empty()
                    {
                        let _ = tx.send(Command::Connect {
                            ip: ip_input.clone(),
                            vin: None,
                        });
                    }
                });

            if !scan.log.is_empty() {
                ui.add_space(20.0);
                log_view(ui, scan.log, card_width);
            }
            ui.add_space(32.0);
        });
}

/// The log at the bottom of the screen: status changes and raw errors in a
/// short scrolling box that follows the newest line, with a Copy button.
fn log_view(ui: &mut egui::Ui, log: &[String], card_width: f32) {
    ui.horizontal(|ui| {
        ui.label(theme::section_label("LOG"));
        if ui.small_button("Copy").clicked() {
            ui.ctx().copy_text(log.join("\n"));
        }
    });
    ui.add_space(6.0);
    egui::Frame::new()
        .fill(theme::SURFACE)
        .stroke(egui::Stroke::new(1.0_f32, theme::LINE_SOFT))
        .inner_margin(egui::Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(card_width + 40.0);
            egui::ScrollArea::vertical()
                .id_salt("connect_log")
                .max_height(160.0)
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    for line in log {
                        ui.label(
                            egui::RichText::new(line)
                                .font(egui::FontId::monospace(11.0))
                                .color(theme::TEXT_2),
                        );
                    }
                });
        });
}

/// The worker's status: scanning, connecting, or what went wrong.
fn status_line(ui: &mut egui::Ui, status: &str) {
    ui.horizontal_wrapped(|ui| {
        ui.label(
            egui::RichText::new("State ·")
                .font(egui::FontId::proportional(12.0))
                .color(theme::TEXT_3),
        );
        ui.label(
            egui::RichText::new(status)
                .font(egui::FontId::proportional(12.0))
                .color(theme::TEXT_2),
        );
    });
}

/// The scan results: one row per vehicle with its VIN, address and a
/// Connect button.
fn found_vehicles(ui: &mut egui::Ui, tx: &Sender<Command>, found: &[FoundVehicle]) {
    if found.is_empty() {
        ui.label(theme::mono_dim("No vehicles found."));
        return;
    }
    ui.label(theme::section_label("FOUND"));
    ui.add_space(6.0);
    for v in found {
        ui.horizontal(|ui| {
            ui.label(theme::mono(v.vin.as_deref().unwrap_or("(no VIN)")));
            ui.add_space(12.0);
            ui.label(theme::mono_dim(&v.ip.to_string()));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::ghost_button_with_icon(ui, "Connect", Some(theme::icon_plug)).clicked() {
                    let _ = tx.send(Command::Connect {
                        ip: v.ip.to_string(),
                        vin: v.vin.clone(),
                    });
                }
            });
        });
        ui.add_space(4.0);
    }
}

/// The cable's state and, when a Linux port needs an address, the network
/// service that could give it one; re-checked at most every 2 s. The
/// service is only looked up when it's needed. When the result changes,
/// the state and the ports it came from go to `log`.
fn cable_state(ui: &egui::Ui, log: &mut Vec<String>) -> (CableState, NetworkService) {
    type Cached = (f64, CableState, NetworkService, Vec<linklocal::Port>);
    let id = ui.scope_id().with("cable_state");
    let now = ui.ctx().input(|i| i.time);
    let cached: Option<Cached> = ui.data(|d| d.get_temp(id));
    if let Some((at, state, service, _)) = &cached {
        if now - at < 2.0 {
            // Keep the next check scheduled even if this frame came early.
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs_f64(2.0 - (now - at)));
            return (state.clone(), *service);
        }
    }
    let (state, ports) = linklocal::cable_check();
    let service = match state {
        CableState::NeedsAddress(_) => linklocal::network_service(),
        _ => NetworkService::Other,
    };
    let changed = cached
        .as_ref()
        .is_none_or(|(_, s, sv, p)| *s != state || *sv != service || *p != ports);
    if changed {
        log.push(format!("cable check: {state:?}"));
        if ports.is_empty() {
            log.push("  no wired Ethernet ports".to_string());
        }
        for port in &ports {
            log.push(format!("  {}", linklocal::describe_port(port)));
        }
        if service != NetworkService::Other {
            log.push(format!("  network service: {service:?}"));
        }
    }
    ui.data_mut(|d| d.insert_temp(id, (now, state.clone(), service, ports)));
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_secs(2));
    (state, service)
}

/// After this many seconds of waiting, the card suggests what to check.
const WAIT_ADVICE_AFTER: f64 = 90.0;

/// What the connect screen remembers about the cable between frames.
#[derive(Clone, Default)]
struct CableWatch {
    /// The port waiting for its address, and when the wait began (egui
    /// time, seconds).
    waiting: Option<(String, f64)>,
    /// A scan was started since the port became ready, so the ready card
    /// is hidden until the state changes again.
    ready_dismissed: bool,
}

/// egui's clock, in seconds.
fn now(ui: &egui::Ui) -> f64 {
    ui.ctx().input(|i| i.time)
}

/// Update what's remembered about the cable for this frame's `state`.
fn watch_cable(ui: &egui::Ui, state: &CableState, scan_started: bool) -> CableWatch {
    let id = ui.scope_id().with("cable_watch");
    let mut watch: CableWatch = ui.data(|d| d.get_temp(id)).unwrap_or_default();
    match state {
        CableState::Waiting(label) => {
            if watch.waiting.as_ref().map(|(l, _)| l) != Some(label) {
                watch.waiting = Some((label.clone(), now(ui)));
            }
        }
        _ => watch.waiting = None,
    }
    if matches!(state, CableState::Ready { .. }) {
        watch.ready_dismissed |= scan_started;
    } else {
        watch.ready_dismissed = false;
    }
    ui.data_mut(|d| d.insert_temp(id, watch.clone()));
    watch
}

/// The port has its link-local address: say so until the user scans.
fn ready_card(ui: &mut egui::Ui, label: &str, address: std::net::Ipv4Addr, card_width: f32) {
    card(ui, "READY", card_width, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                egui::RichText::new(format!("{label} has "))
                    .font(egui::FontId::proportional(13.0))
                    .color(theme::TEXT_2),
            );
            ui.label(theme::mono(&address.to_string()));
            ui.label(
                egui::RichText::new(". Scan the network to find the car.")
                    .font(egui::FontId::proportional(13.0))
                    .color(theme::TEXT_2),
            );
        });
    });
}

/// A port waiting for its self-assigned address: a spinner, the time
/// waited, and after [`WAIT_ADVICE_AFTER`] what to check.
fn waiting_card(ui: &mut egui::Ui, label: &str, waited: f64, card_width: f32) {
    card(ui, "WAITING FOR AN ADDRESS", card_width, |ui| {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.add_space(8.0);
            ui.label(theme::mono(&format!(
                "Waiting for an address… {} s",
                waited as u64
            )));
        });
        ui.add_space(8.0);
        let text = if waited < WAIT_ADVICE_AFTER {
            format!(
                "{label} is connected and set to get its address automatically. The car has \
                 no DHCP server, so the system gives the port a 169.254.x.x address by itself \
                 once DHCP gives up, which can take up to a minute."
            )
        } else {
            format!(
                "Still no address. Unplug the cable from the computer and plug it back in, and \
                 check that {label} is set to get its IPv4 address automatically (DHCP)."
            )
        };
        ui.label(
            egui::RichText::new(text)
                .font(egui::FontId::proportional(13.0))
                .color(theme::TEXT_2),
        );
    });
    // Keep the counter moving.
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_secs(1));
}

/// A card frame with a heading.
fn card(ui: &mut egui::Ui, heading: &str, card_width: f32, body: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(theme::SURFACE)
        .stroke(egui::Stroke::new(1.0_f32, theme::LINE_SOFT))
        .inner_margin(egui::Margin::symmetric(32, 28))
        .show(ui, |ui| {
            ui.set_width(card_width);
            theme::section_header(ui, heading);
            body(ui);
        });
}

/// A card with a heading, an explanation and optionally a command to copy.
fn info_card(ui: &mut egui::Ui, heading: &str, text: &str, command: Option<&str>, card_width: f32) {
    card(ui, heading, card_width, |ui| {
        ui.label(
            egui::RichText::new(text)
                .font(egui::FontId::proportional(13.0))
                .color(theme::TEXT_2),
        );
        if let Some(command) = command {
            ui.add_space(12.0);
            commands_block(ui, command);
        }
        updates_hint(ui);
    });
}

/// The note under each cable card: it follows the cable by itself, but a
/// new adapter or link takes a moment to show up.
fn updates_hint(ui: &mut egui::Ui) {
    ui.add_space(12.0);
    ui.label(
        egui::RichText::new(
            "This updates by itself. After plugging in an adapter or cable, give it a few \
             seconds: a new USB adapter and the link to the car each take a moment to appear.",
        )
        .font(egui::FontId::proportional(12.0))
        .color(theme::TEXT_3),
    );
}

/// Card shown when no wired port has a link, so there's nothing to scan.
fn no_link_card(ui: &mut egui::Ui, port: &str, card_width: f32) {
    info_card(
        ui,
        "NO CABLE LINK",
        &format!(
            "{port} has no link. Plug the cable into the car and switch the car on \
             (accessory mode is enough); the adapter only brings the link up while the \
             car's gateway is awake."
        ),
        None,
        card_width,
    );
}

/// Card shown when a plugged-in cable has no `169.254.x.x` address: with
/// NetworkManager, a button that sets it up; always, the commands to do it
/// by hand for the system's network service.
fn link_local_card(
    ui: &mut egui::Ui,
    tx: &Sender<Command>,
    iface: &str,
    service: NetworkService,
    card_width: f32,
) {
    let explanation = match service {
        NetworkService::NetworkManager => {
            "NetworkManager can add a temporary link-local connection for it \
             (no root needed; it's gone when you unplug)."
        }
        NetworkService::Networkd => {
            "This system uses systemd-networkd: add the file below once, or give the \
             port a temporary address."
        }
        NetworkService::Other => {
            "NetworkManager wasn't found. Give the port a temporary address with the \
             command below."
        }
    };
    egui::Frame::new()
        .fill(theme::SURFACE)
        .stroke(egui::Stroke::new(1.0_f32, theme::LINE_SOFT))
        .inner_margin(egui::Margin::symmetric(32, 28))
        .show(ui, |ui| {
            ui.set_width(card_width);
            theme::section_header(ui, "NO LINK-LOCAL ADDRESS");
            ui.label(
                egui::RichText::new(format!(
                    "{iface} is plugged in but has no 169.254.x.x address, so the car can't be reached. {explanation}"
                ))
                .font(egui::FontId::proportional(13.0))
                .color(theme::TEXT_2),
            );
            ui.add_space(12.0);
            let commands = linklocal::manual_commands(iface, service);
            if service == NetworkService::NetworkManager {
                if theme::ghost_button(ui, &format!("Set up link-local on {iface}")).clicked() {
                    let _ = tx.send(Command::SetupLinkLocal { iface: iface.to_string() });
                }
                ui.add_space(8.0);
                egui::CollapsingHeader::new("Or do it yourself")
                    .id_salt("link_local_commands")
                    .show(ui, |ui| commands_block(ui, &commands));
            } else {
                commands_block(ui, &commands);
            }
            updates_hint(ui);
        });
}

/// Commands in monospace with a Copy button.
fn commands_block(ui: &mut egui::Ui, commands: &str) {
    ui.label(theme::mono(commands));
    if ui.small_button("Copy").clicked() {
        ui.ctx().copy_text(commands.to_string());
    }
}

fn meta_pair(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.label(
            egui::RichText::new(label)
                .font(egui::FontId::proportional(12.0))
                .color(theme::TEXT_2),
        );
        ui.label(
            egui::RichText::new("·")
                .font(egui::FontId::proportional(12.0))
                .color(theme::TEXT_3),
        );
        ui.label(
            egui::RichText::new(value)
                .font(egui::FontId::monospace(12.0))
                .color(theme::TEXT_3),
        );
    });
}
