use super::*;
use base64::{Engine as _, prelude::BASE64_STANDARD};
use serde_json::json;
use std::path::PathBuf;

const DOMAIN: &str = "U1JTAnjaYmRgYmBkAIMGCCNr1apV/Kk5BbmJFal6JcmpRZkpXP8ZAAEAAP//flwJmw==";
const IP: &str = "U1JTAnjaYmRgY2SAACaW0wyFDCDiv4ACI+8OBiQAFviPDBgAAQAA//8l5xJp";
const MIXED: &str =
    "U1JTAnjaYmJgYmBkAIMGCCNr1apV/Kk5BbmJFal6JcmpRZkpXP8ZGNigqhgYWU4zFDKAiP//GQABAAD//3S8DiI=";

fn fixture(mode: &str, dns: &str, detour: &str, sets: bool) -> Value {
    let rules = if sets {
        json!([
            {"tag":"geosite-category-ru","fileName":"geosite-category-ru.srs","action":"direct","content":DOMAIN},
            {"tag":"geosite-category-ru-ads","fileName":"geosite-category-ru@ads.srs","action":"block","content":DOMAIN},
            {"tag":"geoip-ru","fileName":"geoip-ru.srs","action":"direct","content":IP},
            {"tag":"user-ruleset-0123456789ab","fileName":"my-list.srs","action":"direct","content":DOMAIN},
        ])
    } else {
        json!([])
    };
    json!({
        "contractVersion":5,"mode":mode,"logLevel":"warn","localMixedPort":1080,
        "profile":{"id":"0123456789abcdef","uuid":"11111111-2222-3333-4444-555555555555",
            "host":"node.example.com","port":443,"type":"tcp","security":"reality","encryption":"none",
            "alpn":[],"sni":"www.example.org","fingerprint":"chrome","flow":"xtls-rprx-vision",
            "realityPublicKey":"pUbLiCkEyAbCdEfGhIjKlMnOpQrStUvWxYz0123456","realityShortId":"a1b2c3d4",
            "engine":"sing-box","xhttpMode":"auto"},
        "dns":{"mode":dns,"dohServer":"8.8.8.8","dohPath":"/dns-query","dohSni":"dns.google","detour":detour},
        "tun":{"interfaceName":"NothingVpn","addressCidr":"auto","mtu":1500,"stack":"","autoRoute":true,"strictRoute":true},
        "xmux":{"maxConcurrency":"16-32","maxConnections":"0","cMaxReuseTimes":"0","hMaxRequestTimes":"600-900","hMaxReusableSecs":"1800-3000"},
        "tunAppProcessPaths":[r"C:\Program Files\Browser\browser.exe",r"D:\Games\Client\game.exe"],
        "domainExceptions":[],"ruleSets":rules
    })
}

fn parse(v: Value) -> ConnectRequest {
    serde_json::from_value(v).unwrap()
}
fn golden_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/NothingVpn.Application.Tests/Golden/SingBox")
        .join(format!("{name}.json"))
}

fn assert_golden(v: Value, name: &str) {
    // Здесь уже нормализованные Windows-пути эталона (не Path::absolute Linux).
    // Проверяем чистый генератор независимо от платформы; публичный generate тестируется отдельно.
    let r = parse(v);
    let paths = r
        .rule_sets
        .iter()
        .map(|s| PathBuf::from(format!(r"C:\NothingVpnGolden\rulesets\{}", s.file_name)))
        .collect::<Vec<_>>();
    let tags = collect_ip_tags(&r).unwrap();
    let actual = singbox::render(&r, &paths, &tags, None).unwrap();
    let expected: Value =
        serde_json::from_slice(&std::fs::read(golden_path(name)).unwrap()).unwrap();
    assert_eq!(actual, expected, "{name}");
}

#[test]
fn all_24_dotnet_golden_matrix() {
    for mode in ["proxy", "tun", "tun_apps"] {
        for dns in ["doh", "system"] {
            for detour in ["direct", "proxy"] {
                for sets in [false, true] {
                    let name = format!(
                        "{mode}.{dns}.{detour}.{}",
                        if sets { "rulesets" } else { "norulesets" }
                    );
                    assert_golden(fixture(mode, dns, detour, sets), &name);
                }
            }
        }
    }
}

#[test]
fn four_transport_goldens() {
    for mode in ["proxy", "tun"] {
        let mut v = fixture(mode, "doh", "direct", false);
        v["profile"] = json!({"id":"fedcba9876543210","uuid":"66666666-7777-8888-9999-aaaaaaaaaaaa",
            "host":"ws.example.net","port":8443,"type":"ws","security":"tls","encryption":"none","sni":"cdn.example.net",
            "alpn":["h2","http/1.1"],"fingerprint":"firefox","wsPath":"/ws-path","wsHost":"cdn.example.net",
            "engine":"sing-box","xhttpMode":"auto"});
        assert_golden(v, &format!("profile-tls-ws.{mode}"));
        let mut v = fixture(mode, "system", "direct", false);
        v["profile"] = json!({"id":"00ff00ff00ff00ff","uuid":"bbbbbbbb-cccc-dddd-eeee-ffffffffffff",
            "host":"203.0.113.10","port":2053,"type":"grpc","security":"none","encryption":"none",
            "alpn":[],"grpcServiceName":"grpc-service","engine":"sing-box","xhttpMode":"auto"});
        assert_golden(v, &format!("profile-grpc-none.{mode}"));
    }
}

fn root() -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(r"C:\NothingVpnGolden\rulesets")
    } else {
        PathBuf::from("/NothingVpnGolden/rulesets")
    }
}
fn upstream() -> LocalSocksUpstream<'static> {
    LocalSocksUpstream {
        port: 41000,
        username: "test-user",
        password: "test-password",
        process_path: if cfg!(windows) {
            r"C:\Program Files\NothingVpn\xray.exe"
        } else {
            "/test/xray.exe"
        },
    }
}

#[test]
fn service_uses_own_rule_names_and_classifies_actual_bytes() {
    let mut v = fixture("proxy", "doh", "direct", true);
    v["ruleSets"][0]["tag"] = json!("geoip-misleading-name");
    v["ruleSets"][2]["tag"] = json!("geosite-misleading-name");
    let plan = generate(parse(v), &root(), None).unwrap();
    assert_eq!(plan.rule_sets.len(), 4);
    let path = &plan.rule_sets[0].path;
    assert_eq!(path.parent(), Some(root().as_path()));
    let name = path.file_name().unwrap().to_str().unwrap();
    assert_eq!(
        name,
        format!(
            "00-{}.srs",
            &format!(
                "{:x}",
                Sha256::digest(BASE64_STANDARD.decode(DOMAIN).unwrap())
            )[..16]
        )
    );
    assert_eq!(
        plan.sing_box["route"]["rule_set"][0]["path"],
        path.to_str().unwrap()
    );
    assert_eq!(
        plan.sing_box["dns"]["rules"],
        json!([
            {"rule_set":["geoip-misleading-name"],"server":"bootstrap-local"},
            {"rule_set":["user-ruleset-0123456789ab"],"server":"bootstrap-local"},
        ])
    );
    assert!(plan.xray.is_none());
}

#[test]
fn srs_compiled_versions_and_invalid_headers() {
    for (content, expected) in [
        (DOMAIN, false),
        (IP, true),
        (MIXED, true),
        (
            "U1JTAXjaYmRgYmBkAAFGBzCDcdWqVasEUnMKchMrUvVKklOLMlP0eP8zAAIAAP//hjkJzw==",
            false,
        ),
        (
            "U1JTAnjaYmRkZGJgYmBkAIMGCCNr1apV/Kk5BbmJFal6JcmpRZkpXP8ZGBmYGNigChkYWU4zFDKAiP//GRg4GRl3/2dgYAAEAAD//xoYD+0=",
            true,
        ),
        (
            "U1JTAnjaYmRkYGJgYRSMS8ksSk0uidFLrUjMLchJVfnPwMDMyAYR/c/ACAgAAP//wl8LEg==",
            false,
        ),
        (
            "U1JTAnjaYmQQYGBkAIMGCCNr1apV/Kk5BbmJFal6JcmpRZkpXP8ZAAEAAP//gHAJqQ==",
            false,
        ),
        (
            "U1JTA3jaVMhBCoJAGAXg/6WkZhlWq9at5S9qM6uoa7Qx/ReC0jAONGeaK3SLLlSQQfR4i+89EIEABLbSIwJ9chyw9t5n0uqudFLYSkxTBxjXjZHKhojFlZ1uZRMhfMZItsysdsycAI8Joj2zOjCnSK/mdu/FFOJkiuysLqffkSP6rhlCK71dgJarbPAcObP674veAQAA//+GpikK",
            false,
        ),
        (
            "U1JTAnjaYmRgYmBkAAMHCENq1apVfKk5BbmJFal6JcmpRZkprFAVDIwsB1YwMLAcWPH//38GQAAAAP//JpsN3Q==",
            true,
        ),
        (
            "U1JTBHjaYmRgYmBkAAMHCENq1apVfKk5BbmJFal6JcmpRZkpoowMjCwHGJgYJP4zAAIAAP//vtcJ9Q==",
            true,
        ),
    ] {
        assert_eq!(
            srs::has_ip_conditions(&BASE64_STANDARD.decode(content).unwrap()),
            Ok(expected)
        );
    }
    for bad in [b"".as_slice(), b"SRS\x05", b"SRS\x02\x00"] {
        assert_eq!(
            srs::has_ip_conditions(bad),
            Err(ConfigError::InvalidRuleSet)
        );
    }
}

#[test]
fn rejects_broken_direct_rules_and_wrong_engine_context() {
    let mut v = fixture("proxy", "doh", "direct", true);
    v["ruleSets"][0]["content"] = json!("AA==");
    assert_eq!(
        generate(parse(v.clone()), &root(), None).err(),
        Some(ConfigError::InvalidRuleSet)
    );
    v["dns"]["mode"] = json!("system");
    assert!(generate(parse(v), &root(), None).is_ok());
    let mut v = fixture("proxy", "doh", "direct", false);
    assert_eq!(
        generate(parse(v.clone()), &root(), Some(&upstream())).err(),
        Some(ConfigError::InvalidRuntime)
    );
    v["profile"]["engine"] = json!("xray");
    assert_eq!(
        generate(parse(v), &root(), None).err(),
        Some(ConfigError::InvalidRuntime)
    );
}

#[test]
fn xray_reality_xhttp_and_socks_bridge_preserve_defaults_order_and_link_xmux() {
    let mut v = fixture("tun", "doh", "direct", true);
    v["profile"]["engine"] = json!("auto");
    v["profile"]["host"] = json!("203.0.113.7");
    v["profile"]["type"] = json!("xhttp");
    v["profile"]["xhttpPath"] = json!("/xh");
    v["profile"]["xhttpMode"] = json!("stream-up");
    v["profile"]["xhttpExtra"] = json!({"xPaddingBytes":"100-1000"});
    v["domainExceptions"] =
        json!([{"domain":"direct.example","includeSubdomains":true,"enabled":true}]);
    let plan = generate(parse(v.clone()), &root(), Some(&upstream())).unwrap();
    let x = plan.xray.unwrap();
    let out = &x["outbounds"][0];
    assert_eq!(
        x["inbounds"][0],
        json!({"tag":"socks-in","listen":"127.0.0.1","port":41000,"protocol":"socks",
        "settings":{"auth":"password","accounts":[{"user":"test-user","pass":"test-password"}],"udp":true,"ip":"127.0.0.1"}})
    );
    assert_eq!(
        out["settings"],
        json!({"address":"203.0.113.7","port":443,"id":"11111111-2222-3333-4444-555555555555","encryption":"none"})
    );
    assert_eq!(
        out["streamSettings"]["xhttpSettings"],
        json!({"path":"/xh","mode":"stream-up","extra":{
            "xPaddingBytes":"100-1000","xmux":{"maxConcurrency":"16-32","maxConnections":"0","cMaxReuseTimes":"0","hMaxRequestTimes":"600-900","hMaxReusableSecs":"1800-3000"}
        }})
    );
    let sb = plan.sing_box;
    assert_eq!(
        sb["outbounds"][0],
        json!({"type":"socks","tag":"proxy","server":"127.0.0.1","server_port":41000,"version":"5","username":"test-user","password":"test-password"})
    );
    let rules = sb["route"]["rules"].as_array().unwrap();
    let process = rules
        .iter()
        .position(|r| r["process_path"][0] == upstream().process_path)
        .unwrap();
    assert_eq!(
        rules[process + 1],
        json!({"ip_cidr":["203.0.113.7/32"],"action":"route","outbound":"direct"})
    );
    let exception = rules
        .iter()
        .position(|r| r["domain_suffix"][0] == "direct.example")
        .unwrap();
    let secure = rules
        .iter()
        .position(|r| r["domain"][0] == "dns.google")
        .unwrap();
    let rule_set = rules
        .iter()
        .position(|r| r["rule_set"][0] == "geosite-category-ru")
        .unwrap();
    let quic = rules.iter().position(|r| r["protocol"] == "quic").unwrap();
    assert!(process < exception && exception < secure && secure < rule_set && rule_set < quic);
    v["profile"]["xhttpExtra"]["xmux"] = json!({"maxConnections":2});
    let x = generate(parse(v), &root(), Some(&upstream()))
        .unwrap()
        .xray
        .unwrap();
    assert_eq!(
        x["outbounds"][0]["streamSettings"]["xhttpSettings"]["extra"]["xmux"],
        json!({"maxConnections":"2"})
    );
}

#[test]
fn raw_tcp_vision_and_tls_ws_without_flow() {
    let mut v = fixture("proxy", "doh", "direct", false);
    v["profile"]["engine"] = json!("xray");
    let x = generate(parse(v.clone()), &root(), Some(&upstream()))
        .unwrap()
        .xray
        .unwrap();
    assert_eq!(x["outbounds"][0]["streamSettings"]["network"], "raw");
    assert_eq!(x["outbounds"][0]["settings"]["flow"], "xtls-rprx-vision");
    v["profile"]["security"] = json!("tls");
    v["profile"]["type"] = json!("ws");
    v["profile"]["wsPath"] = json!("/ws");
    v["profile"]["alpn"] = json!(["h2"]);
    let x = generate(parse(v), &root(), Some(&upstream()))
        .unwrap()
        .xray
        .unwrap();
    assert!(x["outbounds"][0]["settings"].get("flow").is_none());
    assert_eq!(
        x["outbounds"][0]["streamSettings"]["tlsSettings"],
        json!({"serverName":"www.example.org","fingerprint":"chrome","alpn":["h2"]})
    );
}

#[test]
fn rejects_oversized_srs_lengths_deep_rules_and_truncated_blocks() {
    use flate2::{Compression, write::ZlibEncoder};
    use std::io::Write;
    fn compressed(raw: &[u8]) -> Vec<u8> {
        let mut bytes = b"SRS\x04".to_vec();
        let mut z = ZlibEncoder::new(&mut bytes, Compression::default());
        z.write_all(raw).unwrap();
        z.finish().unwrap();
        bytes
    }
    // Переполнение varint, длина больше лимита, оборванный массив доменных строк.
    for raw in [
        vec![0xff; 10],
        vec![0x81, 0x80, 0x80, 0x40],
        vec![1, 0, 3, 1, 8, b'a'],
        vec![1, 0, 253],
    ] {
        assert_eq!(
            srs::has_ip_conditions(&compressed(&raw)),
            Err(ConfigError::InvalidRuleSet)
        );
    }
    let mut nested = vec![1];
    for _ in 0..101 {
        nested.extend([1, 0, 1]);
    }
    assert_eq!(
        srs::has_ip_conditions(&compressed(&nested)),
        Err(ConfigError::InvalidRuleSet)
    );
}

#[test]
fn invalid_tun_identity_and_missing_doh_sni_do_not_yield_plan() {
    let mut v = fixture("tun", "doh", "direct", false);
    v["tun"]["addressCidr"] = json!("not-cidr");
    assert_eq!(
        generate(parse(v.clone()), &root(), None).err(),
        Some(ConfigError::InvalidRequest)
    );
    v["tun"]["addressCidr"] = json!("auto");
    v["dns"]["dohSni"] = json!(" ");
    assert_eq!(
        generate(parse(v), &root(), None).err(),
        Some(ConfigError::InvalidRequest)
    );
}
