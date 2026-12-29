//! Знак окна и трея на сетке 32×32. Варианты различаются также силуэтом индикатора.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum State {
    App,
    Offline,
    Online,
    Warning,
}

fn pixel(x: f32, y: f32, state: State) -> [u8; 4] {
    const INK: [u8; 4] = [18, 23, 25, 255];
    const MINT: [u8; 4] = [183, 239, 232, 255];
    const PAPER: [u8; 4] = [237, 241, 237, 255];
    let (ground, stroke) = match state {
        State::App => (INK, MINT),
        State::Offline => ([55, 69, 75, 255], PAPER),
        State::Online => (MINT, INK),
        State::Warning => ([245, 182, 118, 255], INK),
    };
    let edge = x
        .min(y)
        .min(32. - x)
        .min(32. - y)
        .min((x + y - 6.) * 0.707)
        .min((58. - x - y) * 0.707);
    if edge < 0. {
        return [0; 4];
    }
    if edge < 1.15 {
        return if state == State::Offline {
            PAPER
        } else if state == State::App {
            MINT
        } else {
            INK
        };
    }
    // Геометрическая строчная n со срезом, повторяющим угол кнопки.
    let stem = (6.0..11.).contains(&x) && (14.0..25.).contains(&y);
    let arch = (11.0..26.).contains(&x)
        && (7.0..25.).contains(&y)
        && x + y >= 23.
        && x - y <= 13.
        && (x >= 21. || y < 12. || x - y > 8. || x + y < 29.);
    let signal = match state {
        State::Offline => (6.0..11.).contains(&x) && (9.0..11.).contains(&y),
        State::Warning => (x - 8.5).abs() + (y - 8.5).abs() <= 3.5,
        State::Online => (x - 8.5).powi(2) + (y - 8.5).powi(2) <= 9.,
        State::App => (6.0..11.).contains(&x) && (6.0..11.).contains(&y),
    };
    if stem || arch || signal {
        stroke
    } else {
        ground
    }
}

pub fn rgba(side: u32, state: State) -> Vec<u8> {
    let mut bytes = Vec::with_capacity((4 * side * side) as usize);
    for y in 0..side {
        for x in 0..side {
            let mut sum = [0u32; 4];
            for dy in 0..4 {
                for dx in 0..4 {
                    let pos =
                        |p, offset| (p as f32 + (offset as f32 + 0.5) / 4.) * 32. / side as f32;
                    let sample = pixel(pos(x, dx), pos(y, dy), state);
                    for (dst, src) in sum.iter_mut().zip(sample) {
                        *dst += u32::from(src);
                    }
                }
            }
            let count = (sum[3] / 255).max(1);
            bytes.extend(sum[..3].iter().map(|v| (v / count) as u8));
            bytes.push((sum[3] / 16) as u8);
        }
    }
    bytes
}
