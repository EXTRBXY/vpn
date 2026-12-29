//! Connecting Bridge: два терминала и соединяющий их пролёт на сетке 32×32.
//! В трее форма пролёта кодирует состояние независимо от цвета.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum State {
    #[allow(dead_code)] // Используется генератором ICO, не бинарником трея.
    App,
    Offline,
    Online,
    Warning,
}

fn inside(x: f32, y: f32, polygon: &[(f32, f32)]) -> bool {
    let mut result = false;
    for (&(ax, ay), &(bx, by)) in polygon.iter().zip(polygon.iter().cycle().skip(1)) {
        if (ay > y) != (by > y) && x < (bx - ax) * (y - ay) / (by - ay) + ax {
            result = !result;
        }
    }
    result
}

fn pixel(x: f32, y: f32, state: State) -> [u8; 4] {
    const INK: [u8; 4] = [18, 23, 25, 255];
    const MINT: [u8; 4] = [183, 239, 232, 255];
    const PAPER: [u8; 4] = [237, 241, 237, 255];
    const MUTED: [u8; 4] = [142, 161, 165, 255];
    const AMBER: [u8; 4] = [245, 182, 118, 255];
    const FRAME: [u8; 4] = [73, 91, 94, 255];
    let edge = (x - 1.)
        .min(y - 1.)
        .min(31. - x)
        .min(31. - y)
        .min((x + y - 7.) * 0.707)
        .min((57. - x - y) * 0.707);
    if edge < 0. {
        return [0; 4];
    }
    if edge < 1. {
        return FRAME;
    }

    // Два отражённых, угловых терминала. Никаких мелких деталей, которые
    // теряются при отображении в системном трее (16 физических px).
    let terminal = |x, y| {
        inside(
            x,
            y,
            &[
                (5., 12.),
                (12., 5.),
                (19., 5.),
                (15., 9.),
                (13., 9.),
                (9., 13.),
                (9., 16.),
                (5., 20.),
            ],
        )
    };
    let tint = match state {
        State::Offline => MUTED,
        State::Online => MINT,
        State::App | State::Warning => PAPER,
    };
    // Вторая половина — поворот первой на 180°. Центр соединения находится
    // на оси симметрии; не зависит от цветового режима Windows.
    if terminal(x, y) || terminal(32. - x, 32. - y) {
        return tint;
    }
    // Пролёт: параллелограмм со срезами 45°, соединяющий два терминала.
    let span = inside(x, y, &[(7., 22.), (22., 7.), (25., 10.), (10., 25.)]);
    if span {
        // Разрез поперёк пролёта — разрыв соединения; знак предупреждения
        // оставляет разрывы по обе стороны от центрального янтарного узла.
        let longitudinal = x - y;
        return match state {
            State::App | State::Online => MINT,
            State::Offline if longitudinal.abs() >= 5. => MUTED,
            State::Warning if longitudinal.abs() >= 8. => MUTED,
            State::Warning if (x - 16.).abs() + (y - 16.).abs() <= 3.5 => AMBER,
            _ => INK,
        };
    }
    INK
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bridge_states_differ_at_tray_size() {
        for side in [16, 24, 32, 64, 256] {
            let app = rgba(side, State::App);
            let offline = rgba(side, State::Offline);
            let online = rgba(side, State::Online);
            let warning = rgba(side, State::Warning);
            assert_eq!(app.len(), (side * side * 4) as usize);
            assert_eq!(app[3], 0);
            assert_ne!(app, offline);
            assert_ne!(online, offline);
            assert_ne!(warning, offline);
            let middle = ((side / 2 * side + side / 2) * 4) as usize;
            assert_ne!(&online[middle..middle + 3], &offline[middle..middle + 3]);
        }
    }
}
