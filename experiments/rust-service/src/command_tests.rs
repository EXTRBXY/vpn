use super::*;
use base64::{Engine as _, prelude::BASE64_STANDARD};
use connect::Detour;
use nothing_vpn_domain::SINGLE_LIMIT;
use nothing_vpn_protocol::{MAX_FRAME_BYTES, Mode};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncWriteExt, duplex},
    runtime::Builder,
};

fn connect() -> Value {
    json!({
        "contractVersion":5,"id":43,"type":"connect","request":{
            "contractVersion":5,"mode":"proxy","logLevel":"warn","localMixedPort":10808,
            "profile":{"id":"test","uuid":"11111111-1111-1111-1111-111111111111","host":"node.example","port":443,
              "type":"tcp","security":"tls","encryption":"none","alpn":[],"engine":"auto","xhttpMode":"auto"},
            "dns":{"mode":"doh","dohServer":"resolver.example","dohPath":"","dohSni":"","detour":"proxy"},
            "tun":{"interfaceName":"","addressCidr":"auto","mtu":9000,"stack":"","autoRoute":true,"strictRoute":true},
            "xmux":{"maxConcurrency":"4","maxConnections":"8","cMaxReuseTimes":"0","hMaxRequestTimes":"9","hMaxReusableSecs":"1"},
            "domainExceptions":[{"domain":"Пример.РФ.","includeSubdomains":true,"enabled":true}],
            "tunAppProcessPaths":[],"ruleSets":[{"tag":"one","action":"block","fileName":"one.srs","content":"AQI="}]
        }
    })
}

fn rejected(frame: &Value, code: &str) {
    let reply = dispatch(&serde_json::to_vec(frame).unwrap(), |_| {
        panic!("Некорректный запрос передан ядру")
    });
    assert_eq!(reply.id, Some(43));
    assert_eq!(reply.kind, "error");
    assert_eq!(reply.error.as_ref().unwrap().code, code);
    let response = serde_json::to_string(&reply).unwrap();
    for secret in ["node.example", "11111111-", "private-value"] {
        assert!(!response.contains(secret));
    }
}

#[test]
fn validates_before_dispatch_and_normalizes_tun_apps() {
    let mut frame = connect();
    frame["request"]["mode"] = json!("tun_apps");
    frame["request"]["tunAppProcessPaths"] = if cfg!(windows) {
        json!([r"C:\Apps\sample.exe", r"C:\apps\SAMPLE.EXE", "bad.txt"])
    } else {
        json!(["/Apps/sample.exe", "/apps/SAMPLE.EXE", "bad.txt"])
    };
    let reply = dispatch(&serde_json::to_vec(&frame).unwrap(), |command| {
        let Command::Connect { request: r, engine } = command else {
            panic!()
        };
        assert!(engine == Engine::SingBox);
        assert_eq!(r.mode, Mode::TunApps);
        assert_eq!(r.tun_app_process_paths.len(), 1);
        assert_eq!(r.tun.mtu, 1500);
        assert_eq!(r.dns.doh_path, "/dns-query");
        assert!(r.dns.detour == Detour::Direct);
        assert_eq!(r.xmux.max_connections, "0");
        assert_eq!(r.domain_exceptions[0].domain, "xn--e1afmkfd.xn--p1ai");
        assert_eq!(r.rule_sets[0].content, [1, 2]);
        Ok(EngineStatus::stopped())
    });
    assert_eq!(reply.id, Some(43));
    assert_eq!(reply.kind, "result");
}

#[test]
fn rejects_incompatible_versions_and_mixed_envelopes() {
    rejected(
        &json!({"contractVersion":6,"id":43,"type":"connect","request":"future"}),
        "version",
    );
    let mut frame = connect();
    frame["request"]["contractVersion"] = json!(4);
    rejected(&frame, "version");
    for kind in ["getStatus", "disconnect", "unknown"] {
        let mut frame = connect();
        frame["type"] = json!(kind);
        rejected(&frame, "protocol");
    }
    for field in ["status", "error", "log"] {
        let mut frame = connect();
        frame[field] = json!({});
        rejected(&frame, "protocol");
    }
    for field in ["config", "outputPath"] {
        let mut frame = connect();
        frame["request"][field] = json!("private-value");
        rejected(&frame, "protocol");
    }
}

#[test]
fn rejects_bad_endpoints_domains_and_rules_without_echoing_input() {
    for (pointer, value, code) in [
        ("/profile/uuid", json!("private-value"), "failed"),
        ("/profile/host", json!(" "), "failed"),
        ("/profile/id", json!(""), "failed"),
        ("/profile/port", json!(65536), "failed"),
        ("/localMixedPort", json!(0), "failed"),
        ("/mode", json!("tun_apps"), "failed"),
        ("/mode", json!("unknown"), "protocol"),
        ("/profile/engine", json!("unsupported"), "protocol"),
        ("/profile/security", json!("reality"), "failed"),
        ("/profile/encryption", json!("private-value"), "failed"),
        ("/profile/echConfigList", json!("!"), "failed"),
        ("/domainExceptions/0/domain", json!("127.0.0.1"), "failed"),
        ("/ruleSets/0/tag", json!(" "), "failed"),
        ("/ruleSets/0/action", json!("proxy"), "protocol"),
        ("/ruleSets/0/fileName", json!(r"..\secret.srs"), "failed"),
        ("/ruleSets/0/content", json!("!"), "protocol"),
        ("/ruleSets/0/content", json!(""), "protocol"),
        ("/ruleSets/0/content", Value::Null, "protocol"),
    ] {
        let mut frame = connect();
        let request = &mut frame["request"];
        let (parent, field) = pointer.rsplit_once('/').unwrap();
        request.pointer_mut(parent).unwrap()[field] = value;
        rejected(&frame, code);
    }
    let mut frame = connect();
    frame["request"]["domainExceptions"]
        .as_array_mut()
        .unwrap()
        .push(json!({"domain":"xn--e1afmkfd.xn--p1ai","enabled":true,"includeSubdomains":false}));
    rejected(&frame, "failed");
    let mut frame = connect();
    frame["request"]["ruleSets"]
        .as_array_mut()
        .unwrap()
        .push(json!({"tag":" ONE ","fileName":"b.srs","action":"direct","content":"AQ=="}));
    rejected(&frame, "failed");
}

#[test]
fn resolves_reality_and_xhttp_and_checks_extra() {
    let mut frame = connect();
    let p = &mut frame["request"]["profile"];
    p["security"] = json!("reality");
    p["sni"] = json!("site.example");
    p["realityPublicKey"] = json!("sample");
    p["realityShortId"] = json!("aa");
    assert!(matches!(
        decode(&serde_json::to_vec(&frame).unwrap()),
        Ok(Command::Connect {
            engine: Engine::Xray,
            ..
        })
    ));
    let mut frame = connect();
    frame["request"]["profile"]["type"] = json!("xhttp");
    assert!(matches!(
        decode(&serde_json::to_vec(&frame).unwrap()),
        Ok(Command::Connect {
            engine: Engine::Xray,
            ..
        })
    ));
    frame["request"]["profile"]["engine"] = json!("sing-box");
    rejected(&frame, "failed");
    frame["request"]["profile"]["engine"] = json!("auto");
    for extra in [
        json!({"headers":{"Host":"private-value"}}),
        json!({"xPaddingBytes":"9-1"}),
        json!({"xmux":{"maxConcurrency":3,"maxConnections":2}}),
    ] {
        frame["request"]["profile"]["xhttpExtra"] = extra;
        rejected(&frame, "failed");
    }
}

#[test]
fn rule_limits_use_decoded_bytes_in_original_order() {
    let mut frame = connect();
    let data = BASE64_STANDARD.encode(vec![42; SINGLE_LIMIT]);
    frame["request"]["ruleSets"][0]["content"] = json!(data);
    frame["request"]["ruleSets"]
        .as_array_mut()
        .unwrap()
        .push(json!({"tag":"two","fileName":"two.srs","action":"direct","content":data}));
    let body = serde_json::to_vec(&frame).unwrap();
    assert!(body.len() < MAX_FRAME_BYTES as usize);
    let reply = dispatch(&body, |cmd| {
        let Command::Connect { request, .. } = cmd else {
            panic!()
        };
        assert_eq!(request.rule_sets[0].tag, "one");
        assert_eq!(request.rule_sets[1].tag, "two");
        assert!(
            request
                .rule_sets
                .iter()
                .all(|r| r.content.len() == SINGLE_LIMIT)
        );
        Ok(EngineStatus::stopped())
    });
    assert_eq!(reply.kind, "result");
    frame["request"]["ruleSets"]
        .as_array_mut()
        .unwrap()
        .push(json!({"tag":"three","fileName":"three.srs","action":"block","content":"AA=="}));
    rejected(&frame, "failed");
    frame["request"]["ruleSets"]
        .as_array_mut()
        .unwrap()
        .truncate(1);
    frame["request"]["ruleSets"][0]["content"] =
        json!(BASE64_STANDARD.encode(vec![0; SINGLE_LIMIT + 1]));
    rejected(&frame, "protocol");
}

#[test]
fn stalled_reads_and_writes_time_out_without_sleeping() {
    Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .unwrap()
        .block_on(async {
            for prefix in [vec![5], vec![5, 0, 0, 0, b'{']] {
                let (mut client, mut server) = duplex(512);
                client.write_all(&prefix).await.unwrap();
                if prefix.len() == 1 {
                    client.shutdown().await.unwrap();
                }
                let start = tokio::time::Instant::now();
                serve_one(&mut server, |_| panic!()).await.unwrap();
                if prefix.len() > 1 {
                    assert_eq!(start.elapsed(), Duration::from_secs(30));
                }
                let reply = Message::read(&mut client).await.unwrap().unwrap();
                assert_eq!(reply.error.unwrap().code, "protocol");
                assert_eq!(reply.id, None);
            }
            let (mut client, mut server) = duplex(64);
            Message::new("getStatus", Some(1))
                .write(&mut client)
                .await
                .unwrap();
            let e = serve_status(&mut server, EngineStatus::stopped)
                .await
                .unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::TimedOut);
        });
}

#[test]
fn frame_size_boundary_and_header_only_rejection() {
    Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
        .block_on(async {
            let mut frame = MAX_FRAME_BYTES.to_le_bytes().to_vec();
            frame.extend_from_slice(br#"{"contractVersion":5,"type":"getStatus","id":43}"#);
            frame.resize(4 + MAX_FRAME_BYTES as usize, b' ');
            let body = read_frame(&mut frame.as_slice()).await.unwrap().unwrap();
            assert!(matches!(decode(&body), Ok(Command::GetStatus)));
            let (mut client, mut server) = duplex(512);
            client
                .write_all(&(MAX_FRAME_BYTES + 1).to_le_bytes())
                .await
                .unwrap();
            serve_one(&mut server, |_| panic!()).await.unwrap();
            let reply = Message::read(&mut client).await.unwrap().unwrap();
            assert_eq!(reply.error.unwrap().code, "protocol");
            assert_eq!(reply.id, None);
        });
}

pub(crate) fn connect_fixture_for_runtime() -> Value {
    connect()
}
