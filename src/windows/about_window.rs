use eframe::egui;

use crate::ui::theme::{self, Palette};

const REPOSITORY: &str = "https://github.com/Nirklav/rust_notepad";
const LICENSE: &str = "https://github.com/Nirklav/rust_notepad/blob/master/License.md";

pub fn show(ctx: &egui::Context, covered: bool) -> bool {
    let mut closed = false;
    let modal_resp = egui::Modal::new(egui::Id::unique("about_modal")).show(ctx, |ui| {
        if covered {
            ui.disable();
        }
        let palette = Palette::for_visuals(ui.visuals());
        ui.set_width(360.0);

        ui.horizontal(|ui| {
            ui.heading("Notepad");
            ui.label(
                egui::RichText::new(format!("v{}", env!("CARGO_PKG_VERSION")))
                    .color(palette.text_muted),
            );
        });
        ui.add_space(2.0);
        ui.label(
            egui::RichText::new("Encrypted tabbed notepad with Google Drive backups.")
                .color(palette.text_muted),
        );

        ui.add_space(8.0);
        ui.separator();
        ui.add_space(8.0);

        egui::Grid::new("about_grid")
            .num_columns(2)
            .spacing([10.0, 8.0])
            .show(ui, |ui| {
                ui.label("Repository:");
                if ui.link(REPOSITORY).clicked() {
                    let _ = open::that(REPOSITORY);
                }
                ui.end_row();

                ui.label("License:");
                if ui.link("MIT License").clicked() {
                    let _ = open::that(LICENSE);
                }
                ui.end_row();
            });

        ui.add_space(14.0);
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::primary_button(ui, true, "Close", egui::vec2(80.0, 28.0)).clicked() {
                    closed = true;
                }
            });
        });
    });

    !covered && (modal_resp.should_close() || closed)
}
