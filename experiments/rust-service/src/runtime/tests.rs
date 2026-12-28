use super::*;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let path =
            std::env::temp_dir().join(format!("nothing-vpn-runtime-{}", Uuid::new_v4().simple()));
        std::fs::create_dir(&path).unwrap();
        Self(path.canonicalize().unwrap())
    }
    fn count(&self) -> usize {
        std::fs::read_dir(&self.0).unwrap().count()
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Default)]
struct Control {
    calls: Vec<(Program, bool)>,
    stops: Vec<(Program, bool)>,
    live: Vec<Arc<Mutex<ChildState>>>,
    reject_check: Option<Program>,
    fail_spawn: Option<Program>,
    fail_stop: Option<Program>,
    hang_check: bool,
    probe: bool,
    owns_listener: bool,
}
struct ChildState {
    program: Program,
    check: bool,
    code: Option<u32>,
}
struct FakeChild {
    state: Arc<Mutex<ChildState>>,
    shared: Arc<Mutex<Control>>,
}
impl ManagedProcess for FakeChild {
    fn owns_listener(&mut self, _port: u16) -> io::Result<bool> {
        Ok(self.shared.lock().unwrap().owns_listener)
    }
    fn exit_code(&mut self) -> io::Result<Option<u32>> {
        Ok(self.state.lock().unwrap().code)
    }
    fn stop(&mut self, _: Duration) -> io::Result<()> {
        let mut c = self.shared.lock().unwrap();
        let mut s = self.state.lock().unwrap();
        c.stops.push((s.program, s.check));
        if c.fail_stop == Some(s.program) && s.code.is_none() {
            return Err(io::Error::other("stop"));
        }
        s.code.get_or_insert(1);
        Ok(())
    }
}
struct Fake {
    ctrl: Arc<Mutex<Control>>,
    root: PathBuf,
    now: Instant,
}
impl Fake {
    fn new(root: &Path) -> Self {
        Self {
            ctrl: Arc::new(Mutex::new(Control {
                probe: true,
                owns_listener: true,
                ..Control::default()
            })),
            root: root.to_owned(),
            now: Instant::now(),
        }
    }
}
impl Backend for Fake {
    type Child = FakeChild;
    fn executable(&self, p: Program) -> io::Result<PathBuf> {
        Ok(self.root.join(match p {
            Program::SingBox => "sing-box.exe",
            Program::Xray => "xray.exe",
        }))
    }
    fn spawn(&mut self, p: Program, check: bool, config: &Path) -> io::Result<Self::Child> {
        let mut c = self.ctrl.lock().unwrap();
        c.calls.push((p, check));
        assert!(config.is_file());
        let content: Value = serde_json::from_slice(&std::fs::read(config).unwrap()).unwrap();
        assert!(content.is_object());
        if c.fail_spawn == Some(p) && !check {
            return Err(io::Error::other("start"));
        }
        let code = if check && !c.hang_check {
            Some(if c.reject_check == Some(p) { 1 } else { 0 })
        } else {
            None
        };
        let state = Arc::new(Mutex::new(ChildState {
            program: p,
            check,
            code,
        }));
        c.live.push(state.clone());
        Ok(FakeChild {
            state,
            shared: self.ctrl.clone(),
        })
    }
    fn probe(&mut self, _: u16) -> bool {
        self.ctrl.lock().unwrap().probe
    }
    fn pause(&mut self, d: Duration) {
        self.now += d;
    }
    fn now(&self) -> Instant {
        self.now
    }
}
fn request(xray: bool, mode: &str, id: &str) -> ConnectRequest {
    let paths = if cfg!(windows) {
        json!([r"C:\Test\app.exe"])
    } else {
        json!(["/Test/app.exe"])
    };
    serde_json::from_value(json!({
        "contractVersion":5,"mode":mode,"logLevel":"warn","localMixedPort":10808,
        "profile":{"id":id,"uuid":"11111111-2222-3333-4444-555555555555","host":"node.example","port":443,
            "type":if xray {"xhttp"}else{"tcp"},"security":"tls","encryption":"none","alpn":[],"engine":"auto","xhttpMode":"auto"},
        "dns":{"mode":"system","dohServer":"8.8.8.8","dohPath":"/dns-query","dohSni":"dns.google","detour":"direct"},
        "tun":{"interfaceName":"NothingVpn","addressCidr":"auto","mtu":1500,"stack":"","autoRoute":true,"strictRoute":true},
        "xmux":{"maxConcurrency":"16-32","maxConnections":"0","cMaxReuseTimes":"0","hMaxRequestTimes":"600-900","hMaxReusableSecs":"1800-3000"},
        "tunAppProcessPaths":paths,"domainExceptions":[],"ruleSets":[{"tag":"one","action":"block","fileName":"ignored.srs","content":"AQI="}]
    })).unwrap()
}
fn setup() -> (Temp, Arc<Mutex<Control>>, Runtime<Fake>) {
    let temp = Temp::new();
    let fake = Fake::new(&temp.0);
    let shared = fake.ctrl.clone();
    let runtime = Runtime::new(fake, temp.0.clone()).unwrap();
    (temp, shared, runtime)
}

#[test]
fn three_modes_and_idempotent_disconnect() {
    for mode in ["proxy", "tun", "tun_apps"] {
        let (temp, shared, mut r) = setup();
        let status = r.connect(request(false, mode, "profile-one")).unwrap();
        assert!(status.is_running);
        assert_eq!(status.profile_id.as_deref(), Some("profile-one"));
        assert_eq!(
            shared.lock().unwrap().calls,
            [(Program::SingBox, true), (Program::SingBox, false)]
        );
        assert_eq!(temp.count(), 1);
        assert!(r.poll().unwrap().is_running);
        assert!(!r.disconnect().unwrap().is_running);
        assert!(!r.disconnect().unwrap().is_running);
        assert_eq!(temp.count(), 0);
    }
}
#[test]
fn reject_bad_new_plan_keeps_previous_session() {
    let (temp, _, mut r) = setup();
    r.connect(request(false, "tun", "original")).unwrap();
    let mut invalid = request(false, "tun", "next");
    invalid.tun.address_cidr = "broken".into();
    assert_eq!(r.connect(invalid).err(), Some(RuntimeError::InvalidRequest));
    assert_eq!(r.status().profile_id.as_deref(), Some("original"));
    assert_eq!(temp.count(), 1);
    r.disconnect().unwrap();
}
#[test]
fn checks_timeout_and_readiness_roll_back() {
    for case in 0..5 {
        let (temp, shared, mut r) = setup();
        {
            let mut c = shared.lock().unwrap();
            match case {
                0 => c.reject_check = Some(Program::SingBox),
                1 => c.hang_check = true,
                2 => c.probe = false,
                3 => c.fail_spawn = Some(Program::SingBox),
                _ => c.owns_listener = false,
            }
        }
        assert!(r.connect(request(false, "proxy", "sample")).is_err());
        assert!(!r.status().is_running);
        assert_eq!(temp.count(), 0);
    }
}
#[test]
fn failed_stop_keeps_handle_files_and_identity_then_retry() {
    let (temp, shared, mut r) = setup();
    r.connect(request(false, "proxy", "original")).unwrap();
    shared.lock().unwrap().fail_stop = Some(Program::SingBox);
    assert_eq!(r.disconnect().err(), Some(RuntimeError::Stop));
    assert!(r.status().is_running);
    assert_eq!(r.status().profile_id.as_deref(), Some("original"));
    assert_eq!(temp.count(), 1);
    assert_eq!(
        r.connect(request(false, "proxy", "new")).err(),
        Some(RuntimeError::Stop)
    );
    assert_eq!(shared.lock().unwrap().calls.len(), 2);
    shared.lock().unwrap().fail_stop = None;
    assert!(!r.poll().unwrap().is_running);
    assert_eq!(temp.count(), 0);
}
#[test]
fn cleanup_failure_does_not_remove_unknown_files_and_can_retry() {
    let (temp, _, mut r) = setup();
    r.connect(request(false, "proxy", "sample")).unwrap();
    let dir = std::fs::read_dir(&temp.0)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let marker = dir.join("unrelated");
    std::fs::write(&marker, b"keep").unwrap();
    assert_eq!(r.disconnect().err(), Some(RuntimeError::Cleanup));
    assert!(!r.status().is_running);
    assert_eq!(std::fs::read(&marker).unwrap(), b"keep");
    std::fs::remove_file(marker).unwrap();
    assert!(!r.disconnect().unwrap().is_running);
    assert_eq!(temp.count(), 0);
}
#[test]
fn spontaneous_exit_is_reported_once_and_cleanup_confirmed() {
    let (temp, shared, mut r) = setup();
    r.connect(request(false, "proxy", "sample")).unwrap();
    shared
        .lock()
        .unwrap()
        .live
        .last()
        .unwrap()
        .lock()
        .unwrap()
        .code = Some(42);
    assert!(!r.poll().unwrap().is_running);
    assert_eq!(temp.count(), 0);
    r.poll().unwrap();
    assert_eq!(
        r.drain_events()
            .filter(|e| *e == Event::UnexpectedExit(Program::SingBox))
            .count(),
        1
    );
}
#[test]
fn xray_order_rollback_and_cascade_stop() {
    for failing in [Program::SingBox, Program::Xray] {
        let (temp, shared, mut r) = setup();
        let s = r.connect(request(true, "proxy", "xray-profile")).unwrap();
        assert!(s.is_running);
        let c = shared.lock().unwrap();
        assert_eq!(
            c.calls,
            [
                (Program::Xray, true),
                (Program::Xray, false),
                (Program::SingBox, true),
                (Program::SingBox, false)
            ]
        );
        let child = c
            .live
            .iter()
            .find(|state| {
                let s = state.lock().unwrap();
                s.program == failing && !s.check
            })
            .unwrap()
            .clone();
        drop(c);
        child.lock().unwrap().code = Some(1);
        assert!(!r.poll().unwrap().is_running);
        assert_eq!(temp.count(), 0);
        assert!(
            shared
                .lock()
                .unwrap()
                .stops
                .contains(&(Program::SingBox, false))
        );
        assert!(
            shared
                .lock()
                .unwrap()
                .stops
                .contains(&(Program::Xray, false))
        );
    }
    let (temp, shared, mut r) = setup();
    shared.lock().unwrap().reject_check = Some(Program::SingBox);
    assert_eq!(
        r.connect(request(true, "proxy", "sample")).err(),
        Some(RuntimeError::Check)
    );
    assert!(!r.status().is_running);
    assert!(
        shared
            .lock()
            .unwrap()
            .stops
            .contains(&(Program::Xray, false))
    );
    assert_eq!(temp.count(), 0);
}
#[test]
fn failed_stop_during_startup_rollback_preserves_session() {
    let (temp, shared, mut r) = setup();
    {
        let mut c = shared.lock().unwrap();
        c.hang_check = true;
        c.fail_stop = Some(Program::SingBox);
    }
    assert_eq!(
        r.connect(request(false, "proxy", "sample")).err(),
        Some(RuntimeError::Check)
    );
    assert!(r.status().is_running);
    assert_eq!(temp.count(), 1);
    shared.lock().unwrap().fail_stop = None;
    assert!(!r.disconnect().unwrap().is_running);
    assert_eq!(temp.count(), 0);
}
#[cfg(unix)]
#[test]
fn symlink_root_is_rejected() {
    let temp = Temp::new();
    let link = temp.0.join("link");
    std::os::unix::fs::symlink(&temp.0, &link).unwrap();
    assert_eq!(
        Runtime::new(Fake::new(&temp.0), link).err(),
        Some(RuntimeError::UnsafeDirectory)
    );
}

#[test]
fn command_dispatch_uses_runtime_status_and_rolls_back_dead_child() {
    use crate::dispatch;
    let (temp, shared, mut r) = setup();
    let mut body = crate::command_tests::connect_fixture_for_runtime();
    body["request"]["dns"]["dohSni"] = json!("dns.google");
    let reply = dispatch(&serde_json::to_vec(&body).unwrap(), |c| r.execute(c));
    assert_eq!(reply.kind, "result");
    assert!(reply.status.unwrap().is_running);
    shared
        .lock()
        .unwrap()
        .live
        .last()
        .unwrap()
        .lock()
        .unwrap()
        .code = Some(1);
    let status = dispatch(
        &serde_json::to_vec(&json!({"contractVersion":5,"id":44,"type":"getStatus"})).unwrap(),
        |c| r.execute(c),
    );
    assert_eq!(status.kind, "result");
    assert!(!status.status.unwrap().is_running);
    assert_eq!(temp.count(), 0);
}

#[cfg(windows)]
#[test]
fn windows_locked_config_is_not_forgotten() {
    use std::os::windows::fs::OpenOptionsExt;
    let (temp, _, mut r) = setup();
    r.connect(request(false, "proxy", "profile")).unwrap();
    let dir = std::fs::read_dir(&temp.0)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let config = dir.join("sing-box.json");
    let locked = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&config)
        .unwrap();
    assert_eq!(r.disconnect().err(), Some(RuntimeError::Cleanup));
    assert!(!r.status().is_running);
    assert!(config.is_file());
    drop(locked);
    assert!(!r.disconnect().unwrap().is_running);
    assert_eq!(temp.count(), 0);
}
