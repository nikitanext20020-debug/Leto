//! Translate only validated VLESS/XHTTP nodes. The Xray process is optional;
//! all OS integration, TUN and application routing stay with sing-box.
use crate::{policy::path_re, profile::Res};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde_json::{json, Value};
use std::net::{Ipv4Addr, TcpListener};

pub fn is_xhttp(out: &Value) -> bool {
    out["type"] == "vless" && out["transport"]["type"] == "xhttp"
}
pub fn split(cfg: &mut Value, xray_path: &str) -> Res<Option<Value>> {
    let mut listeners = Vec::new();
    let mut ins = vec![];
    let mut outs = vec![];
    let mut links = vec![];
    let mut names = vec![];
    let tun = cfg["inbounds"][0]["type"] == "tun";
    for out in cfg["outbounds"]
        .as_array_mut()
        .ok_or("Нет профиля.")?
        .iter_mut()
        .filter(|o| is_xhttp(o))
    {
        let slot = ins.len();
        let tag = format!("xhttp-{slot}");
        let mut key = [0u8; 24];
        getrandom::fill(&mut key).map_err(|_| "Нет ключа для локального канала Xray.")?;
        let pass = URL_SAFE_NO_PAD.encode(key);
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .map_err(|_| "Нет свободного порта Xray.")?;
        let port = listener
            .local_addr()
            .map_err(|_| "Недоступен порт Xray.")?
            .port();
        listeners.push(listener);
        ins.push(json!({"tag":tag,"protocol":"socks","listen":"127.0.0.1","port":port,
            "settings":{"auth":"password","accounts":[{"user":"leto","pass":pass}],"udp":true,"ip":"127.0.0.1"}}));
        links.push(json!({"type":"field","inboundTag":[tag],"outboundTag":tag}));
        let t = &out["transport"];
        let tls = &out["tls"];
        let mut stream = json!({"network":"xhttp","xhttpSettings":{"host":t["host"],"path":t["path"],"mode":t["mode"]}});
        let fp = tls["utls"]["fingerprint"].as_str().unwrap_or("chrome");
        if tls["reality"]["enabled"] == true {
            stream["security"] = json!("reality");
            stream["realitySettings"] = json!({"serverName":tls["server_name"],"fingerprint":fp,
                "password":tls["reality"]["public_key"],"shortId":tls["reality"]["short_id"]});
        } else {
            stream["security"] = json!("tls");
            stream["tlsSettings"] = json!({"serverName":tls["server_name"],"fingerprint":fp});
            if !tls["alpn"].is_null() {
                stream["tlsSettings"]["alpn"] = tls["alpn"].clone()
            }
        }
        let server = out["server"].as_str().ok_or("Нет адреса XHTTP.")?;
        if server.parse::<std::net::IpAddr>().is_err() {
            names.push(server.to_owned())
        }
        outs.push(json!({"tag":tag,"protocol":"vless","settings":{"vnext":[{"address":server,"port":out["server_port"],
            "users":[{"id":out["uuid"],"encryption":"none"}]}]},"streamSettings":stream}));
        *out = json!({"type":"socks","version":"5","tag":out["tag"],"server":"127.0.0.1","server_port":port,"username":"leto","password":pass});
    }
    if ins.is_empty() {
        return Ok(None);
    }
    if tun {
        protect_sidecar(cfg, xray_path)?;
        if !names.is_empty() {
            cfg["dns"]["rules"] = json!([{"domain":names,"action":"route","server":"local"}]);
        }
    }
    Ok(Some(
        json!({"log":{"loglevel":"none"},"inbounds":ins,"outbounds":outs,"routing":{"rules":links}}),
    ))
}

/// Keep the verified Xray sidecar outside its own TUN even when it is
/// started only for an on-demand test and is not part of the selected route.
pub fn protect_sidecar(cfg: &mut Value, xray_path: &str) -> Res<()> {
    // Never feed Xray's upstream TCP sockets back into its own SOCKS input.
    let rules = cfg["route"]["rules"]
        .as_array_mut()
        .ok_or("Нет правил TUN.")?;
    let pos = rules
        .iter()
        .position(|v| {
            v.get("process_path_regex").is_some()
                || v.get("ip_is_private").is_some()
                || v.get("domain_suffix").is_some()
                || v.get("rule_set").is_some()
        })
        .unwrap_or(rules.len());
    rules.insert(pos,json!({"inbound":"desktop","process_path_regex":path_re(xray_path),"action":"route","outbound":"direct"}));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        checks::Gateway,
        policy::{build, Metadata, Settings},
        profile::parse,
    };
    const KEY:&str="vless://11111111-2222-4333-8444-555555555555@example.org:443?security=tls&type=xhttp&path=%2Fa&host=example.org&mode=packet-up";
    #[test]
    fn xhttp_isolated_paths() {
        let p = &parse(KEY).unwrap().items[0].out;
        let mut cfg = build(
            p,
            std::slice::from_ref(p),
            &Settings::default(),
            &Metadata::default(),
            &Gateway::new().unwrap(),
        )
        .unwrap();
        let x = split(&mut cfg, r"C:\VPN\xray.exe").unwrap().unwrap();
        assert_eq!(cfg["outbounds"][0]["type"], "socks");
        assert_ne!(x["inbounds"][0]["port"], x["inbounds"][1]["port"]);
        assert_eq!(
            x["inbounds"][0]["settings"]["accounts"][0]["pass"],
            cfg["outbounds"][0]["password"]
        );
        assert_eq!(
            x["outbounds"][0]["streamSettings"]["xhttpSettings"]["path"],
            "/a"
        );
        assert_eq!(cfg["dns"]["rules"][0]["server"], "local");
        assert!(cfg["route"]["rules"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["process_path_regex"].is_string()));
    }
    #[test]
    #[ignore = "LETO_CORE + LETO_XRAY"]
    fn check_both_cores() {
        use std::{
            io::Write,
            process::{Command, Stdio},
        };
        for key in [
            KEY.to_string(),
            KEY.replace(
                "security=tls",
                &format!(
                    "security=reality&sni=example.org&pbk={}&sid=abcdef12",
                    URL_SAFE_NO_PAD.encode([29u8; 32])
                ),
            ),
        ] {
            let p = &parse(&key).unwrap().items[0].out;
            let mut cfg = build(
                p,
                &[],
                &Settings::default(),
                &Metadata::default(),
                &Gateway::new().unwrap(),
            )
            .unwrap();
            let x = split(&mut cfg, r"C:\VPN\xray.exe").unwrap().unwrap();
            let mut cmd = Command::new(std::env::var("LETO_XRAY").unwrap())
                .args(["run", "-test", "-c", "stdin:"])
                .stdin(Stdio::piped())
                .spawn()
                .unwrap();
            cmd.stdin
                .take()
                .unwrap()
                .write_all(x.to_string().as_bytes())
                .unwrap();
            assert!(cmd.wait().unwrap().success());
            assert!(crate::tests::core("check", cfg).wait().unwrap().success());
        }
    }
}
