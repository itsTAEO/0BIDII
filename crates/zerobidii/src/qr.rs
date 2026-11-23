//! QR codes for pairing your phone with Link.

use qrcode::render::{svg, unicode};
use qrcode::{EcLevel, QrCode};

/// An SVG QR code for `text`.
pub fn svg(text: &str) -> Option<String> {
    let code = QrCode::with_error_correction_level(text, EcLevel::M).ok()?;
    Some(code.render::<svg::Color>().quiet_zone(true).min_dimensions(200, 200).build())
}

/// Print a QR code in the terminal (half-block characters).
pub fn print(text: &str) {
    if let Ok(code) = QrCode::new(text) {
        let s = code
            .render::<unicode::Dense1x2>()
            .dark_color(unicode::Dense1x2::Light)
            .light_color(unicode::Dense1x2::Dark)
            .quiet_zone(true)
            .build();
        println!("{s}");
    }
}
