//! cargo run --release --example icons
#[path = "../src/mark.rs"]
mod mark;
use mark::State;
use std::{fs, path::Path};

fn png(side: u32, state: State) -> Vec<u8> {
    let mut buf = vec![];
    let mut encoder = png::Encoder::new(&mut buf, side, side);
    encoder.set_color(png::ColorType::Rgba);
    encoder
        .write_header()
        .unwrap()
        .write_image_data(&mark::rgba(side, state))
        .unwrap();
    buf
}

fn main() -> std::io::Result<()> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
    fs::create_dir_all(&dir)?;
    fs::write(dir.join("connecting-bridge.png"), png(256, State::App))?;
    let sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256];
    let mut ico = vec![0, 0, 1, 0, sizes.len() as u8, 0];
    let mut payload = vec![];
    for side in sizes {
        let data = png(side, State::App);
        let offset = 6 + 16 * sizes.len() + payload.len();
        ico.extend([side as u8, side as u8, 0, 0, 1, 0, 32, 0]);
        ico.extend((data.len() as u32).to_le_bytes());
        ico.extend((offset as u32).to_le_bytes());
        payload.extend(data);
    }
    ico.extend(payload);
    fs::write(dir.join("connecting-bridge.ico"), ico)?;
    if let Some(out) = std::env::args_os().nth(1) {
        fs::create_dir_all(&out)?;
        for (name, state) in [
            ("offline", State::Offline),
            ("online", State::Online),
            ("warning", State::Warning),
            ("icon", State::App),
        ] {
            fs::write(Path::new(&out).join(format!("{name}.png")), png(128, state))?;
            for side in [16, 24, 32] {
                fs::write(
                    Path::new(&out).join(format!("{name}-{side}.png")),
                    png(side, state),
                )?;
            }
        }
    }
    Ok(())
}
