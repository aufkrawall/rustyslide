//! The tray icon: a sun, drawn at the exact small-icon size so Windows never rescales it.

use rune::TrayIcon;

pub fn sun(size: u32, taskbar_dark: bool) -> TrayIcon {
    let shade = if taskbar_dark { 255 } else { 26 };
    let n = size as f32;
    let centre = n / 2.0;
    let (disc, ray_from, ray_to, ray_half) = (n * 0.20, n * 0.34, n * 0.45, n * 0.05);
    let mut pixels = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let (dx, dy) = (x as f32 + 0.5 - centre, y as f32 + 0.5 - centre);
            // Fold onto the nearest of the eight rays.
            let step = std::f32::consts::FRAC_PI_4;
            let angle = dy.atan2(dx);
            let off = angle - (angle / step).round() * step;
            let radius = dx.hypot(dy);
            let (along, across) = (radius * off.cos(), radius * off.sin());
            let ray = (along - along.clamp(ray_from, ray_to)).hypot(across) - ray_half;
            let distance = ray.min(radius - disc);
            let alpha = (0.5 - distance).clamp(0.0, 1.0);
            pixels.extend_from_slice(&[shade, shade, shade, (alpha * 255.0).round() as u8]);
        }
    }
    TrayIcon::rgba(size, size, pixels)
}
