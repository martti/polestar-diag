use eframe::egui;

use crate::theme;
use crate::worker::{LiveData, LIVE_PIDS};

/// UI state of the live-data tab.
pub struct LiveState {
    /// One flag per entry in `LIVE_PIDS`: true if that value is selected for polling.
    pub selected: Vec<bool>,
    /// Whether to list only selected values. Not currently read by `show`.
    pub show_selected_only: bool,
}

impl Default for LiveState {
    fn default() -> Self {
        let mut selected = vec![false; LIVE_PIDS.len()];
        for i in crate::worker::preset_battery() {
            selected[i] = true;
        }
        Self {
            selected,
            show_selected_only: false,
        }
    }
}

impl LiveState {
    /// Indices into `LIVE_PIDS` of the selected values, in ascending order.
    pub fn selected_indices(&self) -> Vec<usize> {
        self.selected
            .iter()
            .enumerate()
            .filter(|(_, &s)| s)
            .map(|(i, _)| i)
            .collect()
    }

    /// Replace the selection with `indices`; out-of-range indices are ignored.
    pub fn apply_preset(&mut self, indices: &[usize]) {
        self.selected.fill(false);
        for &i in indices {
            if i < self.selected.len() {
                self.selected[i] = true;
            }
        }
    }
}

/// Draw the live tab: value selection, presets and the latest values from
/// `live_data`.
pub fn show(
    ui: &mut egui::Ui,
    live_state: &mut LiveState,
    live_data: Option<&LiveData>,
    _tx: &std::sync::mpsc::Sender<crate::worker::Command>,
) {
    let running = live_data.as_ref().is_some_and(|d| d.running);
    let selected_count = live_state.selected.iter().filter(|&&s| s).count();

    // Controls panel — matching DID scan card style
    egui::Frame::new()
        .fill(theme::SURFACE)
        .stroke(egui::Stroke::new(1.0_f32, theme::LINE_SOFT))
        .inner_margin(egui::Margin::symmetric(28, 20))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());

            // Presets label + buttons
            ui.label(
                egui::RichText::new("PRESETS")
                    .font(egui::FontId::proportional(12.0))
                    .color(theme::TEXT_2),
            );
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                for (label, preset_fn) in [
                    (
                        "Battery",
                        crate::worker::preset_battery as fn() -> Vec<usize>,
                    ),
                    ("Drivetrain", crate::worker::preset_drivetrain),
                    ("Thermal", crate::worker::preset_thermal),
                    ("Charging", crate::worker::preset_charging),
                    ("Heating", crate::worker::preset_heating),
                    ("All", crate::worker::preset_all),
                ] {
                    if preset_btn(ui, label, !running).clicked() && !running {
                        live_state.apply_preset(&preset_fn());
                    }
                }
                if preset_btn(ui, "None", !running).clicked() && !running {
                    live_state.selected.fill(false);
                }

                ui.add_space(16.0);

                let filter_label = if live_state.show_selected_only {
                    "Show all"
                } else {
                    "Selected only"
                };
                if preset_btn(ui, filter_label, true).clicked() {
                    live_state.show_selected_only = !live_state.show_selected_only;
                }
            });

            ui.add_space(12.0);

            // Status line
            if let Some(data) = live_data {
                if data.running {
                    ui.label(theme::mono(&format!(
                        "{:.1} Hz  ·  {} selected  ·  {} cycles",
                        data.rate_hz, selected_count, data.cycle_count,
                    )));
                } else {
                    ui.label(theme::mono(&format!(
                        "{} selected  ·  stopped",
                        selected_count
                    )));
                }
            } else {
                ui.label(theme::mono(&format!("{} selected", selected_count)));
            }
        });

    ui.add_space(12.0);

    // Column header row
    let full_w = ui.available_width();
    let check_w = 32.0;
    let name_w = (full_w - check_w - 320.0).max(100.0);
    let val_w = 100.0;
    let unit_w = 50.0;
    let mm_w = 85.0;

    {
        let (row_rect, _) =
            ui.allocate_exact_size(egui::Vec2::new(full_w, 24.0), egui::Sense::hover());
        let p = ui.painter();
        let cy = row_rect.center().y;
        let mut x = row_rect.min.x;
        x += check_w;
        p.text(
            egui::Pos2::new(x + 4.0, cy),
            egui::Align2::LEFT_CENTER,
            "Name",
            egui::FontId::proportional(11.0),
            theme::TEXT_3,
        );
        x += name_w;
        p.text(
            egui::Pos2::new(x + val_w - 4.0, cy),
            egui::Align2::RIGHT_CENTER,
            "Value",
            egui::FontId::proportional(11.0),
            theme::TEXT_3,
        );
        x += val_w;
        p.text(
            egui::Pos2::new(x + 6.0, cy),
            egui::Align2::LEFT_CENTER,
            "Unit",
            egui::FontId::proportional(11.0),
            theme::TEXT_3,
        );
        x += unit_w;
        p.text(
            egui::Pos2::new(x + mm_w - 4.0, cy),
            egui::Align2::RIGHT_CENTER,
            "Min",
            egui::FontId::proportional(11.0),
            theme::TEXT_3,
        );
        x += mm_w;
        p.text(
            egui::Pos2::new(x + mm_w - 4.0, cy),
            egui::Align2::RIGHT_CENTER,
            "Max",
            egui::FontId::proportional(11.0),
            theme::TEXT_3,
        );

        let bottom = row_rect.max.y;
        p.line_segment(
            [
                egui::Pos2::new(row_rect.min.x, bottom),
                egui::Pos2::new(row_rect.max.x, bottom),
            ],
            egui::Stroke::new(1.0_f32, theme::LINE_SOFT),
        );
    }

    // Scrollable PID list grouped by ECU
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_width(full_w);
            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;

            let mut current_group: &str = "";
            let filter = live_state.show_selected_only;

            for (idx, pid) in LIVE_PIDS.iter().enumerate() {
                // Group header
                if pid.group != current_group {
                    current_group = pid.group;

                    let group_indices: Vec<usize> = LIVE_PIDS
                        .iter()
                        .enumerate()
                        .filter(|(_, p)| p.group == current_group)
                        .map(|(i, _)| i)
                        .collect();
                    let all_selected = group_indices.iter().all(|&i| live_state.selected[i]);
                    let any_selected = group_indices.iter().any(|&i| live_state.selected[i]);

                    if filter && !any_selected {
                        continue;
                    }

                    let row_h = 36.0;
                    let (row_rect, response) = ui.allocate_exact_size(
                        egui::Vec2::new(full_w, row_h),
                        if running {
                            egui::Sense::hover()
                        } else {
                            egui::Sense::click()
                        },
                    );

                    let hovered = response.hovered() && !running;
                    let bg = if hovered {
                        theme::SURFACE_2
                    } else {
                        theme::SURFACE
                    };
                    let p = ui.painter();
                    p.rect_filled(row_rect, 0.0, bg);

                    // Group checkbox
                    let cb_center =
                        egui::Pos2::new(row_rect.min.x + check_w / 2.0, row_rect.center().y);
                    draw_checkbox(
                        p,
                        cb_center,
                        all_selected,
                        any_selected && !all_selected,
                        running,
                    );

                    // Group label
                    p.text(
                        egui::Pos2::new(row_rect.min.x + check_w + 4.0, row_rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        current_group,
                        egui::FontId::proportional(14.0),
                        theme::TEXT,
                    );

                    // Bottom border
                    p.line_segment(
                        [
                            egui::Pos2::new(row_rect.min.x, row_rect.max.y),
                            egui::Pos2::new(row_rect.max.x, row_rect.max.y),
                        ],
                        egui::Stroke::new(1.0_f32, theme::LINE_SOFT),
                    );

                    if response.clicked() && !running {
                        let new_val = !all_selected;
                        for &i in &group_indices {
                            live_state.selected[i] = new_val;
                        }
                    }
                }

                // PID row
                let selected = live_state.selected[idx];
                if filter && !selected {
                    continue;
                }
                let val = live_data.and_then(|d| d.values.get(&idx));
                let row_h = 28.0;

                let (row_rect, response) = ui.allocate_exact_size(
                    egui::Vec2::new(full_w, row_h),
                    if running {
                        egui::Sense::hover()
                    } else {
                        egui::Sense::click()
                    },
                );

                let hovered = response.hovered() && !running;
                let bg = if selected && hovered {
                    theme::SURFACE_3
                } else if hovered {
                    theme::SURFACE_2
                } else {
                    egui::Color32::TRANSPARENT
                };
                let p = ui.painter();
                p.rect_filled(row_rect, 0.0, bg);

                // Checkbox
                let cb_center =
                    egui::Pos2::new(row_rect.min.x + check_w / 2.0, row_rect.center().y);
                draw_checkbox(p, cb_center, selected, false, running);

                let cy = row_rect.center().y;
                let mut x = row_rect.min.x + check_w;

                // Name
                let name_color = if selected { theme::TEXT } else { theme::TEXT_3 };
                p.text(
                    egui::Pos2::new(x + 4.0, cy),
                    egui::Align2::LEFT_CENTER,
                    pid.label,
                    egui::FontId::proportional(13.0),
                    name_color,
                );
                x += name_w;

                // Value
                if let Some(v) = val {
                    let text = format_value(v.current, pid.decimals);
                    p.text(
                        egui::Pos2::new(x + val_w - 4.0, cy),
                        egui::Align2::RIGHT_CENTER,
                        &text,
                        egui::FontId::monospace(13.0),
                        theme::ORANGE,
                    );
                } else if selected && running {
                    p.text(
                        egui::Pos2::new(x + val_w - 4.0, cy),
                        egui::Align2::RIGHT_CENTER,
                        "...",
                        egui::FontId::monospace(13.0),
                        theme::TEXT_3,
                    );
                }
                x += val_w;

                // Unit
                p.text(
                    egui::Pos2::new(x + 6.0, cy),
                    egui::Align2::LEFT_CENTER,
                    pid.unit,
                    egui::FontId::proportional(12.0),
                    theme::TEXT_3,
                );
                x += unit_w;

                // Min
                if let Some(v) = val {
                    p.text(
                        egui::Pos2::new(x + mm_w - 4.0, cy),
                        egui::Align2::RIGHT_CENTER,
                        format_value(v.min, pid.decimals),
                        egui::FontId::monospace(11.0),
                        theme::TEXT_3,
                    );
                }
                x += mm_w;

                // Max
                if let Some(v) = val {
                    p.text(
                        egui::Pos2::new(x + mm_w - 4.0, cy),
                        egui::Align2::RIGHT_CENTER,
                        format_value(v.max, pid.decimals),
                        egui::FontId::monospace(11.0),
                        theme::TEXT_3,
                    );
                }

                // Row separator
                p.line_segment(
                    [
                        egui::Pos2::new(row_rect.min.x + check_w, row_rect.max.y),
                        egui::Pos2::new(row_rect.max.x, row_rect.max.y),
                    ],
                    egui::Stroke::new(1.0_f32, theme::LINE_SOFT),
                );

                if response.clicked() && !running {
                    live_state.selected[idx] = !selected;
                }
            }
        });
}

fn draw_checkbox(
    p: &egui::Painter,
    center: egui::Pos2,
    checked: bool,
    partial: bool,
    disabled: bool,
) {
    let size = 14.0;
    let rect = egui::Rect::from_center_size(center, egui::Vec2::splat(size));

    if checked {
        let fill = if disabled {
            theme::SURFACE_3
        } else {
            theme::ORANGE
        };
        p.rect_filled(rect, 2.0, fill);
        // Checkmark
        let s = egui::Stroke::new(2.0_f32, theme::TEXT);
        let c = center;
        p.line_segment(
            [
                egui::Pos2::new(c.x - 3.5, c.y),
                egui::Pos2::new(c.x - 1.0, c.y + 3.0),
            ],
            s,
        );
        p.line_segment(
            [
                egui::Pos2::new(c.x - 1.0, c.y + 3.0),
                egui::Pos2::new(c.x + 4.0, c.y - 2.5),
            ],
            s,
        );
    } else if partial {
        let fill = if disabled {
            theme::SURFACE_3
        } else {
            theme::SURFACE_2
        };
        p.rect_filled(rect, 2.0, fill);
        p.rect_stroke(
            rect,
            2.0,
            egui::Stroke::new(1.0_f32, theme::ORANGE),
            egui::StrokeKind::Inside,
        );
        // Dash
        p.line_segment(
            [
                egui::Pos2::new(center.x - 3.0, center.y),
                egui::Pos2::new(center.x + 3.0, center.y),
            ],
            egui::Stroke::new(2.0_f32, theme::ORANGE),
        );
    } else {
        let border = if disabled {
            theme::LINE_SOFT
        } else {
            theme::LINE
        };
        p.rect_filled(rect, 2.0, theme::SURFACE_2);
        p.rect_stroke(
            rect,
            2.0,
            egui::Stroke::new(1.0_f32, border),
            egui::StrokeKind::Inside,
        );
    }
}

fn format_value(v: f64, decimals: u8) -> String {
    match decimals {
        0 => format!("{:.0}", v),
        1 => format!("{:.1}", v),
        2 => format!("{:.2}", v),
        3 => format!("{:.3}", v),
        _ => format!("{}", v),
    }
}

fn preset_btn(ui: &mut egui::Ui, text: &str, enabled: bool) -> egui::Response {
    let font = egui::FontId::proportional(12.0);
    let text_color = if enabled { theme::TEXT } else { theme::TEXT_3 };
    let text_w = ui
        .painter()
        .layout_no_wrap(text.to_string(), font.clone(), text_color)
        .size()
        .x;
    let w = (text_w + 24.0).max(70.0);
    let h = 30.0;
    let (rect, response) = ui.allocate_exact_size(
        egui::Vec2::new(w, h),
        if enabled {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    let hovered = response.hovered() && enabled;
    let bg = if hovered {
        theme::SURFACE_3
    } else {
        theme::SURFACE_2
    };
    let border = if hovered {
        theme::ORANGE
    } else {
        theme::LINE_SOFT
    };
    ui.painter().rect_filled(rect, 2.0, bg);
    ui.painter().rect_stroke(
        rect,
        2.0,
        egui::Stroke::new(1.0_f32, border),
        egui::StrokeKind::Inside,
    );
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        text,
        font,
        text_color,
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_selection_is_the_battery_preset() {
        let mut expected = crate::worker::preset_battery();
        expected.sort_unstable();
        expected.dedup();
        assert_eq!(LiveState::default().selected_indices(), expected);
    }

    #[test]
    fn selected_indices_is_empty_when_nothing_selected() {
        let state = LiveState {
            selected: vec![false; LIVE_PIDS.len()],
            show_selected_only: false,
        };
        assert!(state.selected_indices().is_empty());
    }

    #[test]
    fn apply_preset_replaces_selection_and_ignores_out_of_range() {
        assert!(LIVE_PIDS.len() > 2);
        let mut state = LiveState::default();
        state.apply_preset(&[2, 0, LIVE_PIDS.len() + 5]);
        assert_eq!(state.selected_indices(), vec![0, 2]);
        assert_eq!(state.selected.len(), LIVE_PIDS.len());
    }

    #[test]
    fn apply_preset_all_selects_every_preset_index() {
        let mut state = LiveState::default();
        let all = crate::worker::preset_all();
        state.apply_preset(&all);
        let mut expected = all;
        expected.sort_unstable();
        expected.dedup();
        assert_eq!(state.selected_indices(), expected);
    }
}
