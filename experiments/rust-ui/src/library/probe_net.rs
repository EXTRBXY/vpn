//! Endpoint checks. No VPN protocol payload or credentials.
//! Public destinations leave through the physical adapter so TUN cannot
//! complete the handshake locally and report a false ~1 ms.
use super::probe_route;
use std::{
    collections::HashSet,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use tokio::task::JoinSet;

const DNS_LIMIT: Duration = Duration::from_secs(3);
const CONNECT_LIMIT: Duration = Duration::from_secs(3);
const ADDRESS_LIMIT: Duration = Duration::from_millis(1200);
const PARALLEL: usize = 4;

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub(super) struct Target {
    pub(super) id: String,
    pub(super) host: String,
    pub(super) port: u16,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Outcome {
    Millis(u128),
    Failed,
    TimedOut,
}

async fn measure(target: &Target) -> Outcome {
    let addresses = match tokio::time::timeout(
        DNS_LIMIT,
        tokio::net::lookup_host((target.host.as_str(), target.port)),
    )
    .await
    {
        Ok(Ok(addrs)) => addrs.collect::<Vec<_>>(),
        Ok(Err(_)) => return Outcome::Failed,
        Err(_) => return Outcome::TimedOut,
    };
    let deadline = Instant::now() + CONNECT_LIMIT;
    let mut timed_out = false;
    let mut seen = HashSet::new();
    for addr in addresses.into_iter().filter(|addr| seen.insert(*addr)) {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Outcome::TimedOut;
        }
        let start = Instant::now();
        match tokio::time::timeout(remaining.min(ADDRESS_LIMIT), probe_route::connect(addr)).await {
            Ok(Ok(stream)) => {
                let elapsed = start.elapsed().as_millis();
                drop(stream); // No application payload, no credentials sent.
                return Outcome::Millis(elapsed);
            }
            Ok(Err(_)) => {}
            Err(_) => timed_out = true,
        }
    }
    if timed_out {
        Outcome::TimedOut
    } else {
        Outcome::Failed
    }
}

// Bounded concurrency and prompt cancellation, even when DNS is awaiting an
// OS resolver. Results are delivered individually; no whole-list UI reset.
pub(super) async fn batch(
    targets: Vec<Target>,
    cancelled: &AtomicBool,
    mut result: impl FnMut(Target, Outcome),
) {
    let mut pending = targets.into_iter();
    let mut running = JoinSet::new();
    loop {
        if cancelled.load(Ordering::Acquire) {
            running.abort_all();
            return;
        }
        while running.len() < PARALLEL {
            let Some(target) = pending.next() else { break };
            running.spawn(async move {
                let value = measure(&target).await;
                (target, value)
            });
        }
        if running.is_empty() {
            break;
        }
        if let Ok(Some(Ok((target, value)))) =
            tokio::time::timeout(Duration::from_millis(100), running.join_next()).await
        {
            if !cancelled.load(Ordering::Acquire) {
                result(target, value);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    #[test]
    fn loopback_measures_tcp_without_sending_payload_and_closed_port_fails() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let target = Target {
            id: "synthetic".into(),
            host: "127.0.0.1".into(),
            port: listener.local_addr().unwrap().port(),
        };
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        assert!(matches!(rt.block_on(measure(&target)), Outcome::Millis(_)));
        let (mut stream, _) = listener.accept().unwrap();
        use std::io::Read;
        stream
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        assert_eq!(stream.read(&mut [0u8; 1]).unwrap(), 0);
        drop(stream);
        drop(listener);
        assert!(matches!(
            rt.block_on(measure(&target)),
            Outcome::Failed | Outcome::TimedOut
        ));
    }

    #[test]
    fn cancelled_batch_never_connects() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let target = Target {
            id: "test".into(),
            host: "127.0.0.1".into(),
            port: listener.local_addr().unwrap().port(),
        };
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let cancelled = AtomicBool::new(true);
        rt.block_on(batch(vec![target], &cancelled, |_, _| {
            panic!("cancelled batch published")
        }));
        assert!(matches!(listener.accept(),Err(e) if e.kind()==std::io::ErrorKind::WouldBlock));
    }
    #[test]
    fn batch_reports_every_identity_across_multiple_worker_slots() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let targets = (0..9)
            .map(|id| Target {
                id: id.to_string(),
                host: "127.0.0.1".into(),
                port,
            })
            .collect();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let mut ids = HashSet::new();
        rt.block_on(batch(targets, &AtomicBool::new(false), |target, value| {
            assert!(matches!(value, Outcome::Millis(_)));
            assert!(ids.insert(target.id));
        }));
        assert_eq!(ids.len(), 9);
        listener.set_nonblocking(true).unwrap();
        for _ in 0..9 {
            assert!(listener.accept().is_ok());
        }
    }
}
