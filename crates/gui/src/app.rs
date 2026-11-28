use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};

use eframe::egui;

use crate::tabs;
use crate::theme;
use crate::worker::{self, AppState, Command};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Battery,
    Vehicle,
    Dtcs,
    EcuMap,
    DidScan,
    Live,
}

/// The egui application: owns the shared state, the command channel to the
/// worker, and per-tab UI state.
pub struct DiagApp {
    state: Arc<Mutex<AppState>>,
    tx: Sender<Command>,
    active_tab: Tab,
    ip_input: String,
    did_scan_state: tabs::did_scan::DidScanState,
    live_state: tabs::live::LiveState,
    _worker: std::thread::JoinHandle<()>,
}

impl DiagApp {
    /// Create the app, apply the theme and start the worker thread. With `demo`,
    /// start from synthetic sample data instead of an empty state.
    pub fn new(ctx: &egui::Context, demo: bool) -> Self {
        theme::apply(ctx);

        let initial = if demo {
            worker::demo_state()
        } else {
            AppState::default()
        };
        let state = Arc::new(Mutex::new(initial));
        let (tx, rx) = mpsc::channel();
        let worker_handle = if demo {
            let demo_state = Arc::clone(&state);
            let demo_ctx = ctx.clone();
            std::thread::spawn(move || {
                while let Ok(cmd) = rx.recv() {
                    match cmd {
                        Command::StartLive { selected } => {
                            {
                                let mut s = demo_state.lock().unwrap();
                                s.live = Some(worker::LiveData {
                                    values: std::collections::HashMap::new(),
                                    rate_hz: 0.0,
                                    running: true,
                                    cycle_count: 0,
                                });
                            }
                            let mut cycle = 0u64;
                            let start_t = std::time::Instant::now();
                            let mut disconnect_after = false;
                            loop {
                                match rx.try_recv() {
                                    Ok(Command::StopLive) => break,
                                    Ok(Command::Disconnect) => {
                                        disconnect_after = true;
                                        break;
                                    }
                                    Ok(_) => {}
                                    Err(std::sync::mpsc::TryRecvError::Disconnected) => return,
                                    Err(_) => {}
                                }
                                cycle += 1;
                                let t = cycle as f64 * 0.3;
                                let elapsed = start_t.elapsed().as_secs_f32();
                                let rate = if elapsed > 0.1 {
                                    cycle as f32 / elapsed
                                } else {
                                    0.0
                                };
                                {
                                    let mut s = demo_state.lock().unwrap();
                                    if let Some(ref mut live) = s.live {
                                        for &idx in &selected {
                                            if idx >= worker::LIVE_PIDS.len() {
                                                continue;
                                            }
                                            let base = match idx {
                                                0 => 420.0 + 8.0 * (t * 0.5).sin(),
                                                1 => 15.0 + 40.0 * (t * 0.7).sin(),
                                                2 => 74.0 - 0.01 * cycle as f64,
                                                3 => 71.0 - 0.01 * cycle as f64,
                                                4 => 91.14,
                                                5 => 30.0 * (t * 0.7).sin(),
                                                6 => 420.0 + 8.0 * (t * 0.5).sin(),
                                                7 | 8 => 18.0 + 2.0 * (t * 0.1).sin(),
                                                16 | 17 => 25.0 + 5.0 * (t * 0.15).sin(),
                                                18 => 3000.0 * (t * 0.3).sin().abs(),
                                                23 => 60.0 * (t * 0.4).sin().abs(),
                                                24 | 25 => 80.0 * (t * 0.4).sin(),
                                                _ => 10.0 + 5.0 * ((t + idx as f64) * 0.2).sin(),
                                            };
                                            let entry = live.values.entry(idx).or_insert(
                                                worker::LiveValue {
                                                    current: base,
                                                    min: base,
                                                    max: base,
                                                },
                                            );
                                            entry.current = base;
                                            if base < entry.min {
                                                entry.min = base;
                                            }
                                            if base > entry.max {
                                                entry.max = base;
                                            }
                                        }
                                        live.rate_hz = rate;
                                        live.cycle_count = cycle;
                                    }
                                    s.status = format!("Live · {:.1} Hz · {} cycles", rate, cycle);
                                }
                                demo_ctx.request_repaint();
                                std::thread::sleep(std::time::Duration::from_millis(100));
                            }
                            {
                                let mut s = demo_state.lock().unwrap();
                                if let Some(ref mut live) = s.live {
                                    live.running = false;
                                }
                                if disconnect_after {
                                    s.connected = false;
                                    s.status = "Disconnected".to_string();
                                    s.battery = None;
                                    s.vehicle = None;
                                    s.dtcs = None;
                                    s.did_scan = None;
                                    s.live = None;
                                } else {
                                    s.status = "Live polling stopped".to_string();
                                }
                            }
                            demo_ctx.request_repaint();
                            continue;
                        }
                        Command::StopLive => continue,
                        Command::Disconnect => {
                            let mut s = demo_state.lock().unwrap();
                            s.connected = false;
                            s.status = "Disconnected".to_string();
                            s.battery = None;
                            s.vehicle = None;
                            s.dtcs = None;
                            s.did_scan = None;
                            s.live = None;
                            demo_ctx.request_repaint();
                            continue;
                        }
                        _ => {}
                    }

                    let (total, label, is_did_sweep) = match cmd {
                        Command::ReadBattery => (37u32, "Reading battery", false),
                        Command::ScanDtcs => (43, "Scanning ECUs", false),
                        Command::ReadVehicle => (13, "Reading vehicle", false),
                        Command::ReadSoftware => (20, "Reading software versions", false),
                        Command::SweepDids { start, end, .. } => (
                            (end as u32).saturating_sub(start as u32) + 1,
                            "Sweeping DIDs",
                            true,
                        ),
                        _ => continue,
                    };
                    for step in 0..=total {
                        {
                            let mut s = demo_state.lock().unwrap();
                            if is_did_sweep {
                                s.did_scan_progress = Some((step, total));
                            }
                            s.scan_progress = Some((step, total));
                            s.status = format!("{} {}/{}...", label, step, total);
                        }
                        demo_ctx.request_repaint();
                        std::thread::sleep(std::time::Duration::from_millis(60));
                    }
                    {
                        let mut s = demo_state.lock().unwrap();
                        s.scan_progress = None;
                        s.did_scan_progress = None;
                        s.status = format!("{} complete", label);
                        if matches!(cmd, Command::ReadSoftware) {
                            if let Some(ref mut v) = s.vehicle {
                                v.software = worker::demo_software();
                            }
                        }
                    }
                    demo_ctx.request_repaint();
                }
            })
        } else {
            worker::spawn_worker(Arc::clone(&state), rx, ctx.clone())
        };

        Self {
            state,
            tx,
            // `--tab <name>` opens a tab directly (handy for development).
            active_tab: std::env::args()
                .skip_while(|a| a != "--tab")
                .nth(1)
                .and_then(|t| match t.as_str() {
                    "battery" => Some(Tab::Battery),
                    "vehicle" => Some(Tab::Vehicle),
                    "dtcs" => Some(Tab::Dtcs),
                    "ecu-map" => Some(Tab::EcuMap),
                    "did-scan" => Some(Tab::DidScan),
                    "live" => Some(Tab::Live),
                    _ => None,
                })
                .unwrap_or(Tab::Battery),
            ip_input: String::new(),
            did_scan_state: tabs::did_scan::DidScanState::default(),
            live_state: tabs::live::LiveState::default(),
            _worker: worker_handle,
        }
    }
}

impl eframe::App for DiagApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let s = self.state.lock().unwrap();
        let connected = s.connected;
        let status = s.status.clone();
        drop(s);

        if !connected {
            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(theme::BG))
                .show(ui, |ui| {
                    tabs::connect::show(ui, &self.tx, &mut self.ip_input, &status);
                });
            return;
        }

        // ── Connection bar ──
        egui::Panel::top("conn_bar")
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(theme::SURFACE)
                    .stroke(egui::Stroke::new(1.0_f32, theme::LINE_SOFT))
                    .inner_margin(egui::Margin::symmetric(32, 14)),
            )
            .show(ui, |ui| {
                let s = self.state.lock().unwrap();
                let vin_text = s.vin.clone().unwrap_or_default();
                let dtc_count = tabs::dtcs::badge_count(s.dtcs.as_ref());
                let soh_text = s
                    .battery
                    .as_ref()
                    .and_then(|b| b.soh)
                    .map(|v| format!("{:.1} %", v));
                let pack_v = s
                    .battery
                    .as_ref()
                    .and_then(|b| b.pack.as_ref())
                    .map(|p| format!("{:.1} V", p.estimated_pack_voltage()));
                drop(s);

                let bar_height = 40.0;
                ui.set_min_height(bar_height);
                ui.horizontal(|ui| {
                    // Status pip — painted at vertical center after layout
                    let pip_size = 10.0;
                    let (pip_rect, _) = ui.allocate_exact_size(
                        egui::Vec2::new(pip_size, bar_height),
                        egui::Sense::hover(),
                    );
                    let pip_center = egui::Rect::from_center_size(
                        pip_rect.center(),
                        egui::Vec2::splat(pip_size),
                    );
                    let glow = pip_center.expand(3.0);
                    ui.painter().rect_filled(
                        glow,
                        0.0,
                        egui::Color32::from_rgba_premultiplied(0x6A, 0xD1, 0x7A, 18),
                    );
                    ui.painter().rect_filled(pip_center, 0.0, theme::GREEN);

                    ui.add_space(12.0);

                    // Text block — vertically centered via padding
                    let text_block_h = 30.0;
                    let text_pad = (bar_height - text_block_h) / 2.0;
                    ui.vertical(|ui| {
                        ui.add_space(text_pad);
                        ui.label(
                            egui::RichText::new("CONNECTED · POLESTAR 2")
                                .font(egui::FontId::proportional(11.0))
                                .color(theme::TEXT_3),
                        );
                        ui.label(
                            egui::RichText::new(&vin_text)
                                .font(egui::FontId::monospace(14.0))
                                .color(theme::TEXT),
                        );
                    });

                    // Separator line
                    ui.add_space(24.0);
                    let sep_x = ui.cursor().min.x;
                    let sep_top = ui.cursor().min.y;
                    ui.painter().line_segment(
                        [
                            egui::Pos2::new(sep_x, sep_top),
                            egui::Pos2::new(sep_x, sep_top + bar_height),
                        ],
                        egui::Stroke::new(1.0_f32, theme::LINE_SOFT),
                    );
                    ui.add_space(24.0);

                    // Telemetry items — vertically centered
                    if let Some(ref soh) = soh_text {
                        telemetry_item(ui, "SOH", soh, None, bar_height);
                        ui.add_space(20.0);
                    }
                    if let Some(ref pv) = pack_v {
                        telemetry_item(ui, "HV", pv, None, bar_height);
                        ui.add_space(20.0);
                    }
                    if dtc_count > 0 {
                        telemetry_item(
                            ui,
                            "DTCS",
                            &format!("{}", dtc_count),
                            Some(theme::WARN),
                            bar_height,
                        );
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if theme::ghost_button(ui, "Disconnect").clicked() {
                            // Close the socket first: a read waiting on the car
                            // then fails at once and the worker gets to the
                            // Disconnect command instead of finishing the read.
                            if let Some(ref h) = self.state.lock().unwrap().abort {
                                h.abort();
                            }
                            let _ = self.tx.send(Command::Disconnect);
                        }
                    });
                });
            });

        // ── Tab bar (segmented control) ──
        let s = self.state.lock().unwrap();
        let dtc_count = tabs::dtcs::badge_count(s.dtcs.as_ref());
        drop(s);

        egui::Panel::top("tab_bar")
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(theme::BG)
                    .inner_margin(egui::Margin {
                        left: 32,
                        right: 32,
                        top: 14,
                        bottom: 0,
                    }),
            )
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = egui::Vec2::new(1.0, 0.0);
                // Outer frame for the segmented control
                egui::Frame::new()
                    .stroke(egui::Stroke::new(1.0_f32, theme::LINE_SOFT))
                    .inner_margin(1.0)
                    .show(ui, |ui| {
                        let tab_width = (ui.available_width() - 5.0) / 6.0;
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing = egui::Vec2::new(1.0, 0.0);
                            self.tab_button(ui, "Battery", Tab::Battery, tab_width, None);
                            self.tab_button(ui, "Vehicle", Tab::Vehicle, tab_width, None);
                            let dtc_badge = if dtc_count > 0 { Some(dtc_count) } else { None };
                            self.tab_button(ui, "DTCs", Tab::Dtcs, tab_width, dtc_badge);
                            self.tab_button(ui, "ECU map", Tab::EcuMap, tab_width, None);
                            self.tab_button(ui, "DID scan", Tab::DidScan, tab_width, None);
                            self.tab_button(ui, "Live", Tab::Live, tab_width, None);
                        });
                    });
            });

        // ── Status bar ──
        let scan_progress = self.state.lock().unwrap().scan_progress;

        egui::Panel::bottom("status_bar")
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(theme::SURFACE)
                    .stroke(egui::Stroke::new(1.0_f32, theme::LINE_SOFT))
                    .inner_margin(egui::Margin::symmetric(32, 8)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(theme::mono_dim(&status));

                    if let Some((current, total)) = scan_progress {
                        ui.add_space(16.0);
                        let frac = if total > 0 {
                            current as f32 / total as f32
                        } else {
                            0.0
                        };
                        let bar_width = 160.0;
                        let bar_height = 6.0;
                        let (rect, _) = ui.allocate_exact_size(
                            egui::Vec2::new(bar_width, bar_height),
                            egui::Sense::hover(),
                        );
                        let bar_y = rect.center().y - bar_height / 2.0;
                        let bar_rect = egui::Rect::from_min_size(
                            egui::Pos2::new(rect.min.x, bar_y),
                            egui::Vec2::new(bar_width, bar_height),
                        );
                        ui.painter().rect_filled(bar_rect, 2.0, theme::LINE);
                        let fill_rect = egui::Rect::from_min_size(
                            bar_rect.min,
                            egui::Vec2::new(bar_width * frac, bar_height),
                        );
                        ui.painter().rect_filled(fill_rect, 2.0, theme::ORANGE);

                        ui.add_space(8.0);
                        ui.label(theme::mono_dim(&format!("{}/{}", current, total)));
                    }
                });
            });

        // ── Content area ──
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(theme::BG)
                    .inner_margin(egui::Margin {
                        left: 32,
                        right: 32,
                        top: 32,
                        bottom: 24,
                    }),
            )
            .show(ui, |ui| {
                // Page header with action button — generous spacing like the design
                ui.horizontal(|ui| {
                    match self.active_tab {
                        Tab::Battery => {
                            ui.vertical(|ui| {
                                ui.label(theme::section_label("HIGH-VOLTAGE BATTERY"));
                                ui.label(theme::page_title("Pack health"));
                            });
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if theme::accent_button_with_icon(
                                        ui,
                                        "Read pack",
                                        Some(theme::icon_refresh),
                                    )
                                    .clicked()
                                    {
                                        let _ = self.tx.send(Command::ReadBattery);
                                    }
                                    let s = self.state.lock().unwrap();
                                    if let Some(battery) = s.battery.as_ref() {
                                        let report = tabs::battery::format_report(
                                            battery,
                                            s.vehicle.as_ref(),
                                        );
                                        drop(s);
                                        if theme::ghost_button_with_icon(
                                            ui,
                                            "Copy report",
                                            Some(theme::icon_download),
                                        )
                                        .clicked()
                                        {
                                            ui.ctx().copy_text(report);
                                        }
                                    }
                                },
                            );
                        }
                        Tab::Vehicle => {
                            ui.vertical(|ui| {
                                ui.label(theme::section_label("VEHICLE IDENTIFICATION"));
                                ui.label(theme::page_title("Configuration & build"));
                            });
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if theme::accent_button_with_icon(
                                        ui,
                                        "Read",
                                        Some(theme::icon_refresh),
                                    )
                                    .clicked()
                                    {
                                        let _ = self.tx.send(Command::ReadVehicle);
                                    }
                                    // Markdown data report, same as `polestar-diag report`:
                                    // vehicle data plus battery and DTCs if those were read.
                                    let s = self.state.lock().unwrap();
                                    let report = s.vehicle.as_ref().map(|v| {
                                        tabs::vehicle::build_report(
                                            v,
                                            s.battery.as_ref(),
                                            s.dtcs.as_ref(),
                                        )
                                    });
                                    drop(s);
                                    if let Some(report) = report {
                                        let status_id = egui::Id::unique("vehicle_report_status");
                                        // "Save report" (tabs::vehicle::save_report) is hidden for now.
                                        if theme::ghost_button_with_icon(
                                            ui,
                                            "Copy report",
                                            Some(theme::icon_download),
                                        )
                                        .clicked()
                                        {
                                            ui.ctx().copy_text(report);
                                            ui.data_mut(|d| {
                                                d.insert_temp(
                                                    status_id,
                                                    "Report copied".to_string(),
                                                )
                                            });
                                        }
                                        if let Some(msg) =
                                            ui.data(|d| d.get_temp::<String>(status_id))
                                        {
                                            ui.label(theme::mono_dim(&msg));
                                        }
                                    }
                                },
                            );
                        }
                        Tab::Dtcs => {
                            ui.vertical(|ui| {
                                ui.label(theme::section_label("DIAGNOSTIC TROUBLE CODES"));
                                ui.label(theme::page_title("Fault analysis"));
                            });
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if theme::accent_button_with_icon(
                                        ui,
                                        "Scan all",
                                        Some(theme::icon_search),
                                    )
                                    .clicked()
                                    {
                                        let _ = self.tx.send(Command::ScanDtcs);
                                    }
                                    let s = self.state.lock().unwrap();
                                    let has_dtcs =
                                        s.dtcs.as_ref().is_some_and(|d| !d.dtcs.is_empty());
                                    if has_dtcs {
                                        let report = tabs::dtcs::format_report(
                                            s.dtcs.as_ref().unwrap(),
                                            s.vehicle.as_ref(),
                                        );
                                        drop(s);
                                        if theme::ghost_button_with_icon(
                                            ui,
                                            "Copy report",
                                            Some(theme::icon_download),
                                        )
                                        .clicked()
                                        {
                                            ui.ctx().copy_text(report);
                                        }
                                    }
                                },
                            );
                        }
                        Tab::EcuMap => {
                            ui.vertical(|ui| {
                                ui.label(theme::section_label("ECU TOPOLOGY"));
                                ui.label(theme::page_title("Module map"));
                            });
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if theme::accent_button_with_icon(
                                        ui,
                                        "Re-scan bus",
                                        Some(theme::icon_refresh),
                                    )
                                    .clicked()
                                    {
                                        let _ = self.tx.send(Command::ScanDtcs);
                                    }
                                },
                            );
                        }
                        Tab::DidScan => {
                            ui.vertical(|ui| {
                                ui.label(theme::section_label("DATA IDENTIFIERS"));
                                ui.label(theme::page_title("UDS · ReadDataByIdentifier"));
                            });
                        }
                        Tab::Live => {
                            ui.vertical(|ui| {
                                ui.label(theme::section_label("LIVE DATA"));
                                ui.label(theme::page_title("Real-time monitoring"));
                            });
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let s = self.state.lock().unwrap();
                                    let running = s.live.as_ref().is_some_and(|d| d.running);
                                    drop(s);
                                    if running {
                                        if theme::ghost_button(ui, "Stop").clicked() {
                                            let _ = self.tx.send(Command::StopLive);
                                        }
                                    } else {
                                        let selected = self.live_state.selected_indices();
                                        let has_selection = !selected.is_empty();
                                        if has_selection
                                            && theme::accent_button_with_icon(
                                                ui,
                                                "Start",
                                                Some(theme::icon_refresh),
                                            )
                                            .clicked()
                                        {
                                            let _ = self.tx.send(Command::StartLive { selected });
                                        }
                                    }
                                },
                            );
                        }
                    }
                });
                ui.add_space(24.0);

                // Tab content
                if self.active_tab == Tab::DidScan {
                    let s = self.state.lock().unwrap();
                    let progress = s.did_scan_progress;
                    tabs::did_scan::show(
                        ui,
                        &self.tx,
                        &mut self.did_scan_state,
                        s.did_scan.as_ref(),
                        progress,
                    );
                } else if self.active_tab == Tab::Live {
                    let s = self.state.lock().unwrap();
                    let live_ref = s.live.as_ref();
                    tabs::live::show(ui, &mut self.live_state, live_ref, &self.tx);
                } else {
                    let s = self.state.lock().unwrap();
                    match self.active_tab {
                        Tab::Battery => tabs::battery::show(ui, s.battery.as_ref()),
                        Tab::Vehicle => tabs::vehicle::show(ui, s.vehicle.as_ref(), &self.tx),
                        Tab::Dtcs => tabs::dtcs::show(ui, s.dtcs.as_ref(), s.vehicle.as_ref()),
                        Tab::EcuMap => tabs::ecu_map::show(ui, s.dtcs.as_ref()),
                        Tab::DidScan | Tab::Live => unreachable!(),
                    }
                }
            });
    }
}

fn telemetry_item(
    ui: &mut egui::Ui,
    label: &str,
    value: &str,
    color: Option<egui::Color32>,
    height: f32,
) {
    let text_h = 28.0;
    let pad = (height - text_h) / 2.0;
    ui.vertical(|ui| {
        ui.add_space(pad);
        ui.label(
            egui::RichText::new(label)
                .font(egui::FontId::proportional(10.0))
                .color(theme::TEXT_3),
        );
        ui.label(
            egui::RichText::new(value)
                .font(egui::FontId::monospace(14.0))
                .color(color.unwrap_or(theme::TEXT)),
        );
    });
}

impl DiagApp {
    fn tab_button(
        &mut self,
        ui: &mut egui::Ui,
        text: &str,
        tab: Tab,
        width: f32,
        badge: Option<usize>,
    ) {
        let active = self.active_tab == tab;
        let (bg, fg) = if active {
            (theme::ORANGE, theme::ACCENT_DARK)
        } else {
            (theme::SURFACE, theme::TEXT_2)
        };

        let label_text = if let Some(n) = badge {
            format!("{}  {}", text, n)
        } else {
            text.to_string()
        };

        let btn = egui::Button::new(
            egui::RichText::new(&label_text)
                .font(egui::FontId::proportional(14.0))
                .color(fg),
        )
        .fill(bg)
        .corner_radius(egui::CornerRadius::ZERO)
        .stroke(egui::Stroke::NONE)
        .min_size(egui::Vec2::new(width, 46.0));
        if ui.add(btn).clicked() {
            self.active_tab = tab;
        }
    }
}
