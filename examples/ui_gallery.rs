//! Dev-only gallery of the `src/ui` widgets: `cargo run --example ui_gallery -- [1|2|3] [dark|light]`.
//! Page 1 mocks the main window, page 2 the editor toolbar, page 3 the overlay pill, menu and every icon, page 4 the
//! switch and text dropdown inside a modal (add `open` to start with the dropdown open; Esc then closes only it).
#[allow(dead_code)]
#[path = "../src/ui/mod.rs"]
mod ui;

use eframe::egui::{self, Color32, Frame, Layout, Panel, Sense, Ui, vec2};

struct Gallery {
    page: u8,
    mode: usize,
    delay: usize,
    tool: usize,
    switches: [bool; 3],
    pick: usize,
    open_once: bool,
}

fn shape_menu(ui: &mut Ui) {
    for (ic, t) in [
        (ui::RECT, "Rectangle"),
        (ui::WINDOW, "Window"),
        (ui::FREE, "Freeform"),
        (ui::FULL, "Full screen"),
    ] {
        ui::menu_item(ui, Some(ic), t, t == "Rectangle");
    }
}

fn delay_menu(ui: &mut Ui) {
    for (i, t) in ["No delay", "3 seconds", "5 seconds", "10 seconds"]
        .into_iter()
        .enumerate()
    {
        ui::menu_item(ui, None, t, i == 0);
    }
}

fn left(g: &mut Gallery, ui: &mut Ui, new_label: bool) {
    if new_label {
        ui::icon_text_button(
            ui,
            ui::ADD,
            Some(ui::pal(ui.visuals()).accent),
            "New",
            "New snip (Ctrl+N)",
        );
    } else {
        ui::icon_button_filled(
            ui,
            ui::ADD,
            ui::pal(ui.visuals()).accent,
            "New snip (Ctrl+N)",
        );
    }
    ui.add_space(8.0);
    ui::segmented(
        ui,
        &[(ui::CAMERA, "Snip", true), (ui::VIDEO, "Record", true)],
        &mut g.mode,
    );
    ui.add_space(8.0);
    ui::dropdown_button(ui, "shape", ui::RECT, "Capture mode", shape_menu);
    ui::dropdown_button(
        ui,
        "delay",
        [ui::DELAY0, ui::DELAY3, ui::DELAY5, ui::DELAY10][g.delay],
        "Delay",
        delay_menu,
    );
}

fn home(g: &mut Gallery, ui: &mut Ui) {
    Panel::top("bar")
        .frame(ui::bar_frame(ui.visuals()))
        .exact_size(ui::BAR_H)
        .show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                left(g, ui, true);
                ui::separator(ui);
                ui.add_enabled_ui(false, |ui| {
                    ui::icon_button(ui, ui::TEXT_ACTIONS, "Text actions: open a snip first")
                });
                ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                    ui::icon_button(ui, ui::MORE, "More");
                });
            });
        });
    egui::CentralPanel::default()
        .frame(ui::home_frame(ui.visuals()))
        .show(ui, |ui| {
            ui::hint(
                ui,
                &[
                    ("Press ", false),
                    ("New", true),
                    (" or ", false),
                    ("Super", true),
                    ("+", false),
                    ("Shift", true),
                    ("+", false),
                    ("S", true),
                    (" to take a screenshot", false),
                ],
            );
        });
}

fn editor(g: &mut Gallery, ui: &mut Ui) {
    const LEFT_W: f32 = 38.0 + 8.0 + 77.0 + 8.0 + 48.0 + 8.0 + 48.0;
    const CENTRE_W: f32 = 346.0;
    const RIGHT_W: f32 = 135.0;
    Panel::top("bar")
        .frame(ui::bar_frame(ui.visuals()))
        .exact_size(ui::BAR_H)
        .show(ui, |ui| {
            let start = ui::bar_layout(ui.available_width(), LEFT_W, CENTRE_W, RIGHT_W);
            ui.horizontal_centered(|ui| {
                left(g, ui, false);
                let Some(start) = start else { return };
                ui.add_space(start - LEFT_W - ui.spacing().item_spacing.x);
                ui.spacing_mut().item_spacing.x = 4.0;
                for (i, (ic, ink, tip)) in [
                    (
                        ui::PEN,
                        Some((ui::PEN_FILLED, Color32::from_rgb(0xF7, 0x63, 0x0C))),
                        "Pen",
                    ),
                    (
                        ui::HIGHLIGHTER,
                        Some((ui::HIGHLIGHTER_FILLED, Color32::from_rgb(0xFF, 0xF1, 0x00))),
                        "Highlighter",
                    ),
                    (ui::ERASER, None, "Eraser"),
                    (ui::SHAPES, None, "Shapes"),
                ]
                .into_iter()
                .enumerate()
                {
                    if ui::tool_button(ui, ic, ink, g.tool == i, i != 2, tip).clicked() {
                        g.tool = i;
                    }
                }
                ui::separator(ui);
                ui::tool_button(ui, ui::CROP, None, g.tool == 4, false, "Crop");
                ui::tool_button(
                    ui,
                    ui::TEXT_ACTIONS,
                    None,
                    g.tool == 5,
                    false,
                    "Text actions",
                );
                ui::separator(ui);
                ui.add_enabled_ui(false, |ui| {
                    ui::icon_button(ui, ui::UNDO, "Undo (Ctrl+Z)");
                    ui::icon_button(ui, ui::REDO, "Redo (Ctrl+Y)");
                });
                ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui::icon_button(ui, ui::MORE, "More");
                    ui::separator(ui);
                    ui::icon_button(ui, ui::COPY, "Copy (Ctrl+C)");
                    ui::icon_button(ui, ui::SAVE, "Save (Ctrl+S)");
                });
            });
        });
    egui::CentralPanel::default()
        .frame(ui::canvas_frame(ui.visuals()).inner_margin(ui::CANVAS_PAD))
        .show(ui, |ui| {
            let r = ui.available_rect_before_wrap();
            ui.painter()
                .rect_filled(r, 0.0, Color32::from_rgb(0x6D, 0x8F, 0xB5));
            ui.allocate_rect(r, Sense::hover());
        });
}

fn page3(ui: &mut Ui) {
    let p = ui::pal(ui.visuals());
    Frame::new()
        .fill(Color32::from_rgb(0x30, 0x34, 0x3A))
        .inner_margin(12)
        .show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui::pill(ui, |ui| {
                    let mut m = 0;
                    ui::segmented(
                        ui,
                        &[(ui::CAMERA, "Snip", true), (ui::VIDEO, "Record", true)],
                        &mut m,
                    );
                    ui::dropdown_button(ui, "s", ui::RECT, "Capture mode", shape_menu);
                    ui::separator(ui);
                    ui::icon_button(ui, ui::DISMISS, "Close (Esc)");
                });
            });
            ui.add_space(8.0);
        });
    ui.add_space(8.0);
    ui.horizontal_top(|ui| {
        ui.add_space(16.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            Frame::menu(ui.style()).show(ui, |ui| {
                ui.set_width(176.0);
                ui::menu_item(ui, Some(ui::RECT), "Rectangle", true);
                ui::menu_item(ui, Some(ui::WINDOW), "Window", false);
                ui.add_enabled_ui(false, |ui| {
                    ui::menu_item(ui, Some(ui::FREE), "Freeform (disabled)", false)
                });
                ui::menu_item(ui, None, "No icon", false);
            });
        });
        ui.add_space(24.0);
        ui.vertical(|ui| {
            ui.label("states: normal, disabled, focus (first button)");
            ui.horizontal(|ui| {
                let r = ui::icon_button(ui, ui::SAVE, "focused");
                r.request_focus();
                ui::icon_button(ui, ui::SAVE, "normal");
                ui.add_enabled_ui(false, |ui| ui::icon_button(ui, ui::SAVE, "disabled"));
                ui::tool_button(
                    ui,
                    ui::PEN,
                    Some((ui::PEN_FILLED, Color32::from_rgb(0xF7, 0x63, 0x0C))),
                    true,
                    true,
                    "selected",
                );
                ui::tool_button(ui, ui::ERASER, None, false, false, "plain");
            });
        });
    });
    ui.add_space(12.0);
    egui::Grid::new("icons")
        .spacing(vec2(8.0, 12.0))
        .show(ui, |ui| {
            for (i, (name, ic)) in ui::ALL.iter().enumerate() {
                ui.vertical_centered(|ui| {
                    ui.set_width(88.0);
                    let (r, _) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::hover());
                    let size = if *name == "chevron" {
                        ui::CHEVRON_SIZE
                    } else {
                        ui::ICON_SIZE
                    };
                    ui::paint(ui.painter(), r.center(), *ic, size, p.text);
                    ui.label(egui::RichText::new(*name).size(10.0).color(p.text_dim));
                });
                if i % 9 == 8 {
                    ui.end_row();
                }
            }
        });
}

/// The Settings card's rows in a Modal: a text dropdown, switches (one disabled) and a disabled dropdown.
fn page4(g: &mut Gallery, ui: &mut Ui) {
    let ctx = ui.ctx().clone();
    let p = ui::pal(ui.visuals());
    let frame = Frame::new()
        .fill(p.flyout)
        .stroke(egui::Stroke::new(1.0, p.flyout_border))
        .corner_radius(ui::PILL_RADIUS)
        .inner_margin(egui::Margin::same(20))
        .shadow(ctx.global_style().visuals.popup_shadow);
    let m = egui::Modal::new(egui::Id::unique("gallery-modal"))
        .frame(frame)
        .show(&ctx, |ui| {
            ui.set_width(440.0);
            ui.label(
                egui::RichText::new("APPEARANCE")
                    .size(12.0)
                    .color(p.text_dim),
            );
            let names = ["System", "Light", "Dark"];
            ui.horizontal(|ui| {
                ui.set_min_height(ui::CTRL_H);
                ui.label("Theme");
                ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                    let r = ui::text_dropdown(ui, "theme", "Theme", names[g.pick], "Theme", |ui| {
                        for (i, n) in names.iter().enumerate() {
                            if ui::menu_item(ui, None, n, g.pick == i).clicked() {
                                g.pick = i;
                            }
                        }
                    });
                    if std::mem::take(&mut g.open_once) {
                        egui::Popup::toggle_id(&ctx, egui::Popup::default_response_id(&r));
                    }
                });
            });
            ui.add_space(8.0);
            ui.label(egui::RichText::new("SNIPPING").size(12.0).color(p.text_dim));
            ui::switch(ui, &mut g.switches[0], "Copy each snip to the clipboard");
            ui::switch(ui, &mut g.switches[1], "Let clipboard history keep snips");
            ui.add_enabled_ui(false, |ui| {
                ui::switch(ui, &mut g.switches[2], "Disabled switch (on)");
                ui::switch(ui, &mut false.clone(), "Disabled switch (off)");
                ui.horizontal(|ui| {
                    ui.set_min_height(ui::CTRL_H);
                    ui.label(egui::RichText::new("Disabled dropdown").color(p.text_disabled));
                    ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                        ui::text_dropdown(
                            ui,
                            "off",
                            "Disabled dropdown",
                            "No limit",
                            "Set by SNIPFAST_THEME",
                            |_| {},
                        );
                    });
                });
            });
        });
    if m.should_close() {
        std::process::exit(0);
    }
}

impl eframe::App for Gallery {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        match self.page {
            1 => home(self, ui),
            2 => editor(self, ui),
            4 => {
                egui::CentralPanel::default()
                    .frame(ui::home_frame(ui.visuals()))
                    .show(ui, |_| {});
                page4(self, ui);
            }
            _ => {
                egui::CentralPanel::default()
                    .frame(ui::home_frame(ui.visuals()))
                    .show(ui, page3);
            }
        }
    }
}

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let page = args.iter().find_map(|a| a.parse().ok()).unwrap_or(1);
    let theme = match args.iter().find(|a| *a == "light" || *a == "dark") {
        Some(t) if t == "light" => egui::ThemePreference::Light,
        Some(_) => egui::ThemePreference::Dark,
        None => egui::ThemePreference::System,
    };
    let viewport = egui::ViewportBuilder::default()
        .with_title("ui_gallery")
        .with_inner_size([836.0, 570.0]);
    eframe::run_native(
        "ui_gallery",
        eframe::NativeOptions {
            viewport,
            ..Default::default()
        },
        Box::new(move |cc| {
            ui::install(&cc.egui_ctx);
            cc.egui_ctx.set_theme(theme);
            Ok(Box::new(Gallery {
                page,
                mode: 0,
                delay: 0,
                tool: 0,
                switches: [true, false, true],
                pick: 0,
                open_once: args.iter().any(|a| a == "open"),
            }))
        }),
    )
}
