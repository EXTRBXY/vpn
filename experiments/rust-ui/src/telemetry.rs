use crate::{Preview, Telemetry, TrafficBar};
use nothing_vpn_protocol::TrafficSample;
use slint::{ComponentHandle, Model, ModelRc, VecModel};

fn rate(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} Б/с")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} КиБ/с", bytes as f64 / 1024.)
    } else {
        format!("{:.1} МиБ/с", bytes as f64 / (1024. * 1024.))
    }
}
fn bars(samples: &[TrafficSample]) -> (String, Vec<TrafficBar>) {
    let samples = &samples[samples.len().saturating_sub(20)..];
    let peak = samples
        .iter()
        .map(|s| s.sent_bytes.max(s.received_bytes))
        .max()
        .unwrap_or(0);
    // Одинаковая шкала для приёма и отправки. Нулевые реальные значения не рисуем как ненулевые.
    let scale = if peak > 0 { rate(peak) } else { String::new() };
    let rows = samples
        .iter()
        .map(|sample| {
            let height = |n: u64| {
                if peak == 0 {
                    0.
                } else {
                    (n as f64 / peak as f64) as f32
                }
            };
            let time = i64::try_from(sample.observed_at_ms)
                .ok()
                .and_then(chrono::DateTime::<chrono::Utc>::from_timestamp_millis)
                .map(|t| format!("{} UTC", t.format("%H:%M:%S")))
                .unwrap_or_else(|| "Интервал измерения".into());
            TrafficBar {
                id: sample.observed_at_ms.to_string().into(),
                time: time.into(),
                received: rate(sample.received_bytes).into(),
                sent: rate(sample.sent_bytes).into(),
                received_height: height(sample.received_bytes),
                sent_height: height(sample.sent_bytes),
            }
        })
        .collect();
    (scale, rows)
}
pub fn apply(ui: &Preview, samples: Option<Vec<TrafficSample>>) {
    let g = ui.global::<Telemetry>();
    let selected = usize::try_from(g.get_selected())
        .ok()
        .and_then(|i| g.get_samples().row_data(i))
        .map(|r| r.id);
    let (scale, rows) = bars(samples.as_deref().unwrap_or_default());
    let index = selected
        .and_then(|id| rows.iter().position(|row| row.id == id))
        .map_or(-1, |i| i as i32);
    g.set_samples(ModelRc::new(VecModel::from(rows)));
    g.set_scale(scale.into());
    g.set_selected(index);
}
pub fn sample(ui: &Preview) {
    // Только явный визуальный smoke/snapshot. Рабочий режим никогда не вызывает этот метод.
    let values = [
        12, 10, 15, 20, 17, 45, 19, 32, 28, 12, 25, 45, 37, 48, 31, 20, 51, 16, 24, 32,
    ];
    apply(
        ui,
        Some(
            values
                .into_iter()
                .enumerate()
                .map(|(i, v)| TrafficSample {
                    sent_bytes: v * 2048,
                    received_bytes: v * 65536,
                    observed_at_ms: 1798467200000 + i as u64 * 1000,
                })
                .collect(),
        ),
    );
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn zero_missing_and_shared_scale_are_distinct() {
        let sample = |up, down, id| TrafficSample {
            sent_bytes: up,
            received_bytes: down,
            observed_at_ms: id,
        };
        assert!(bars(&[]).1.is_empty());
        let (scale, rows) = bars(&[sample(0, 0, 1)]);
        assert!(scale.is_empty());
        assert_eq!(rows[0].received_height, 0.);
        assert_eq!(rows[0].received.as_str(), "0 Б/с");
        let (scale, rows) = bars(&[sample(1024, 2048, 1), sample(0, 1024, 2)]);
        assert_eq!(scale, "2.0 КиБ/с");
        assert_eq!(rows[0].received_height, 1.);
        assert_eq!(rows[0].sent_height, 0.5);
        assert_eq!(rows[1].received_height, 0.5);
    }
}
