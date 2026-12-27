use eframe::egui;
use std::sync::{Arc,OnceLock};
pub const APP_ID: &str = "org.bellscheduler.BellScheduler";
pub(crate) const LICENCE: &str = "PolyForm Noncommercial Licence 1.0.0";
pub(crate) const LICENCE_URL: &str = "https://spdx.org/licenses/PolyForm-Noncommercial-1.0.0.html";
pub(crate) const CONTACT: &str = "Wayne Gibcus - wayne@gibcus.net";
pub(crate) const CONTACT_URL: &str = "mailto:wayne@gibcus.net";
pub(crate) const PNG: &[u8] = include_bytes!("../assets/app-icon.png");

pub fn icon() -> Arc<egui::IconData> {
    static ICON: OnceLock<Arc<egui::IconData>> = OnceLock::new();
    ICON.get_or_init(|| {
        Arc::new(eframe::icon_data::from_png_bytes(PNG).expect("embedded bell icon is a valid PNG"))
    })
    .clone()
}

#[test]
fn windows_icon(){assert_eq!(icon().width,128);}

pub(crate) const LICENCE_TEXT: &str = include_str!("../LICENSE.txt");
