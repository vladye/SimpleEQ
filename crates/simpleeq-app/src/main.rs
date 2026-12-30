#![windows_subsystem = "windows"]

mod audio;
mod graph;
mod headphones;
mod i18n;
mod plugins;
mod presets;
mod setup;
mod shell;
mod spectrum;
mod state;
mod tray;
mod ui;
mod update;

pub const TITLE: &str = "SimpleEQ";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arg = |i: usize| args.get(i).map(String::as_str).unwrap_or_default();
    i18n::set_language("");
    match arg(0) {
        "--probe" => std::process::exit(plugins::probe_main(arg(1), arg(2))),
        "--setup" => std::process::exit(setup::elevated_main(arg(1), args.get(2..).unwrap_or_default())),
        _ => {}
    }
    let demo = arg(0) == "--demo";
    let hidden = arg(0) == "--tray" || demo && arg(1) == "hidden";
    let updated = update::at_the_start();
    if !demo && !shell::first_instance() {
        return;
    }

    // `--demo <view> <width> <height>` opens a given state for checking the design.
    let size = (arg(2).parse().unwrap_or(1180.0), arg(3).parse().unwrap_or(740.0));
    let at = args.iter().position(|a| a == update::AT).map(|i| args[i + 1..].to_vec()).unwrap_or_default();
    ui::run(ui::Start { demo, view: arg(1).to_owned(), size, hidden, at, updated });
    update::at_the_end();
}

/// The app icon: headphones with a voice between them, drawn in code. All measures are for a square of 256.
pub fn icon_rgba(n: u32) -> Vec<u8> {
    let unit = 256.0 / n as f32;
    let cover = |d: f32| (0.5 - d / unit).clamp(0.0, 1.0);
    let mix = |a: [f32; 3], b: [f32; 3], t: f32| std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t);
    // Three thin bars would run together in the smallest sizes, so there is one thick one.
    let small = n <= 20;
    let bars: &[[f32; 3]] = if small {
        &[[128.0, 112.0, 200.0]]
    } else {
        &[[91.0, 134.0, 188.0], [128.0, 104.0, 206.0], [165.0, 134.0, 188.0]]
    };
    let (thick, band) = if small { (30.0, 24.0) } else { (18.0, 16.0) };
    let (cup, reach) = if small { (52.0, 76.0) } else { (54.0, 74.0) };
    // Distance to the middle of an upright line with round ends.
    let line = |x: f32, y: f32, at: f32, top: f32, end: f32| {
        let past = (top + thick / 2.0 - y).max(y - end + thick / 2.0).max(0.0);
        ((x - at).powi(2) + past * past).sqrt() - thick / 2.0
    };
    let mut out = Vec::with_capacity((n * n * 4) as usize);
    for py in 0..n {
        for px in 0..n {
            let (x, y) = ((px as f32 + 0.5) * unit, (py as f32 + 0.5) * unit);
            // A square with smooth corners.
            let (u, v) = (((x - 128.0) / 125.0).abs(), ((y - 128.0) / 125.0).abs());
            let edge = ((u.powf(4.8) + v.powf(4.8)).powf(1.0 / 4.8) - 1.0) * 125.0;
            let mut c = mix([29.0, 31.0, 36.0], [12.0, 13.0, 16.0], (x + y) / 512.0);
            // A faint rim, or the icon would be lost on a dark taskbar.
            c = mix(c, [255.0; 3], cover(-edge - unit.max(3.0)) * 0.30);
            let arch = if y < 124.0 {
                (((x - 128.0).powi(2) + (y - 124.0).powi(2)).sqrt() - reach).abs() - band / 2.0
            } else {
                ((x - 128.0).abs() - reach).abs().max(y - 138.0) - band / 2.0
            };
            let sides = line(x, y, cup, 126.0, 196.0).min(line(x, y, 256.0 - cup, 126.0, 196.0));
            let voice = bars.iter().map(|b| line(x, y, b[0], b[1], b[2])).fold(f32::MAX, f32::min);
            c = mix(c, [255.0; 3], cover(arch.min(sides).min(voice)));
            out.extend([c[0] as u8, c[1] as u8, c[2] as u8, (cover(edge) * 255.0) as u8]);
        }
    }
    out
}

/// One picture as Windows wants it in an icon: bottom row first, BGRA, then an empty mask.
pub fn icon_dib(n: u32) -> Vec<u8> {
    let mut out = Vec::new();
    for v in [40, n, n * 2, 1 | 32 << 16, 0, 0, 0, 0, 0, 0] {
        out.extend(v.to_le_bytes());
    }
    let rgba = icon_rgba(n);
    for row in rgba.chunks_exact(n as usize * 4).rev() {
        for p in row.as_chunks::<4>().0 {
            out.extend([p[2], p[1], p[0], p[3]]);
        }
    }
    out.resize(out.len() + (n.div_ceil(32) * 4 * n) as usize, 0);
    out
}

#[cfg(test)]
mod tests {
    use super::icon_dib;

    /// Draws `assets/simpleeq.ico` again after a change to `icon_rgba`:
    /// `cargo test -p simpleeq-app write_icon -- --ignored`
    #[test]
    #[ignore = "writes a file"]
    fn write_icon() {
        let sizes = [16u32, 20, 24, 32, 40, 48, 64, 128, 256];
        // The biggest one packed, as Windows expects it: a third of a megabyte less in every program.
        let packed = |n: u32| {
            let mut out = Vec::new();
            let mut encoder = png::Encoder::new(&mut out, n, n);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.write_header().unwrap().write_image_data(&super::icon_rgba(n)).unwrap();
            out
        };
        let images: Vec<Vec<u8>> = sizes.iter().map(|n| if *n == 256 { packed(*n) } else { icon_dib(*n) }).collect();
        let mut out = vec![0, 0, 1, 0, sizes.len() as u8, 0];
        let mut at = 6 + 16 * sizes.len();
        for (n, image) in sizes.iter().zip(&images) {
            out.extend([*n as u8, *n as u8, 0, 0, 1, 0, 32, 0]); // 256 is written as 0
            out.extend((image.len() as u32).to_le_bytes());
            out.extend((at as u32).to_le_bytes());
            at += image.len();
        }
        images.iter().for_each(|i| out.extend(i));
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets");
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(format!("{dir}/simpleeq.ico"), out).unwrap();
    }
}
