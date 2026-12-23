//! Import data by allowlisting transport fields, never by passing a provider's
//! JSON or YAML configuration to a core.
use super::*;
pub(super) fn is_yaml(s: &str) -> bool {
    !s.starts_with(['[', '{']) && s.lines().any(|l| l.trim_start().starts_with("proxies:"))
}
pub(super) fn yaml(text: &str) -> Res<List> {
    // Aliases, tags and merges are not required for interoperable proxy lists.
    if text.lines().any(|l| {
        l.trim().starts_with("<<:") || l.split_whitespace().any(|w| w.starts_with(['&', '*', '!']))
    }) {
        return Err("Для Clash загрузите YAML без ссылок, якорей и тегов.");
    }
    let doc: Value =
        serde_yaml_ng::from_str(text).map_err(|_| "Проверьте синтаксис Clash YAML.")?;
    clash(&doc)
}
pub(super) fn clash(doc: &Value) -> Res<List> {
    let nodes = doc["proxies"].as_array().ok_or(UNSUP)?;
    if nodes.len() > 2048 {
        return Err(TOO_MANY);
    }
    let mut list = List {
        items: vec![],
        skipped: 0,
    };
    for v in nodes {
        match node(v, true) {
            Ok(x) => list.items.push(x),
            Err(_) => list.skipped += 1,
        }
    }
    if list.items.is_empty() {
        Err(UNSUP)
    } else {
        Ok(list)
    }
}
fn first<'a>(v: &'a Value, fields: &[&str]) -> &'a str {
    fields
        .iter()
        .find_map(|k| v[*k].as_str().filter(|s| !s.is_empty()))
        .unwrap_or("")
}
fn flag(x: &Value) -> bool {
    x == true
        || x == 1
        || x.as_str()
            .is_some_and(|s| matches!(s.to_ascii_lowercase().as_str(), "true" | "1" | "yes"))
}
fn scalar(x: &Value) -> String {
    if x.is_number() {
        x.to_string()
    } else {
        x.as_str().unwrap_or("").to_string()
    }
}
pub(super) fn node(v: &Value, clash: bool) -> Res<Profile> {
    if v.get("detour").is_some()
        || v.get("dialer-proxy").is_some()
        || v.get("plugin").is_some()
        || flag(&v["skip-cert-verify"])
        || flag(&v["tls"]["insecure"])
        || flag(&v["insecure"])
        || v["tls"].get("certificate").is_some()
        || v["tls"].get("certificate_path").is_some()
        || v["tls"].get("certificate_public_key_sha256").is_some()
        || v["tls"]["ech"]["enabled"] == true
        || v["multiplex"]["enabled"] == true
        || v.get("smux").is_some_and(|m| flag(&m["enabled"]))
    {
        return Err(UNSUP);
    }
    let host = first(v, &["server"]).trim_matches(['[', ']']);
    if host.is_empty()
        || host.len() > 253
        || host
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || "/@?#\\".contains(c))
    {
        return Err(BAD);
    }
    let port = scalar(&v[if clash { "port" } else { "server_port" }])
        .parse::<u16>()
        .ok()
        .filter(|n| *n > 0)
        .ok_or(BAD)?;
    let kind = match first(v, &["type"]) {
        "ss" | "shadowsocks" => "shadowsocks",
        "hy2" | "hysteria2" => "hysteria2",
        "socks5" | "socks" => "socks",
        "vless" => "vless",
        "vmess" => "vmess",
        "trojan" => "trojan",
        _ => return Err(UNSUP),
    };
    let mut out = json!({"tag":"proxy","type":kind,"server":host,"server_port":port});
    let title = first(v, &["name", "tag"]);
    let password = scalar(&v["password"]);
    if kind == "shadowsocks" {
        let method = first(v, &["method", "cipher"]);
        let user = URL_SAFE_NO_PAD.encode(format!("{method}:{password}"));
        let addr = if host.contains(':') {
            format!("[{host}]")
        } else {
            host.to_string()
        };
        return Ok(profile(
            title,
            uri(&format!("ss://{user}@{addr}:{port}"))?.out,
        ));
    }
    if kind == "socks" {
        if flag(&v["tls"])
            || flag(&v["tls"]["enabled"])
            || !matches!(first(v, &["version"]), "" | "5")
        {
            return Err(UNSUP);
        }
        out["version"] = json!("5");
        if !first(v, &["username"]).is_empty() {
            out["username"] = json!(v["username"]);
            out["password"] = json!(password);
        }
        return Ok(profile(title, out));
    }
    if matches!(kind, "vless" | "vmess") {
        out["uuid"] = json!(uuid(first(v, &["uuid"]))?);
        if kind == "vless" {
            if !matches!(first(v, &["flow"]), "" | "xtls-rprx-vision")
                || !matches!(first(v, &["encryption"]), "" | "none")
            {
                return Err(UNSUP);
            }
            if !first(v, &["flow"]).is_empty() {
                out["flow"] = v["flow"].clone()
            }
            out["packet_encoding"] = json!("xudp");
        } else {
            out["security"] = json!(or(first(v, &["security", "cipher"]), "auto"));
            out["alter_id"] = json!(scalar(&v[if clash { "alterId" } else { "alter_id" }])
                .parse::<u16>()
                .unwrap_or_default());
        }
    } else {
        if password.is_empty() {
            return Err(BAD);
        }
        out["password"] = json!(password);
        if kind == "hysteria2" && !v["obfs"].is_null() {
            let (m, p) = if clash {
                (first(v, &["obfs"]), first(v, &["obfs-password"]))
            } else {
                (
                    first(&v["obfs"], &["type"]),
                    first(&v["obfs"], &["password"]),
                )
            };
            if m != "salamander" || p.is_empty() {
                return Err(UNSUP);
            }
            out["obfs"] = json!({"type":m,"password":p});
        }
    }
    let mut params = Params::new();
    let mut put = |k: &str, value: &str| {
        if !value.is_empty() {
            params.insert(k.to_owned(), value.to_owned());
        }
    };
    let tls = &v["tls"];
    let reality = if clash {
        &v["reality-opts"]
    } else {
        &tls["reality"]
    };
    let secure = if flag(&reality["enabled"]) || (clash && reality.is_object()) {
        "reality"
    } else if flag(tls)
        || flag(&tls["enabled"])
        || (clash && matches!(kind, "trojan" | "hysteria2"))
    {
        "tls"
    } else {
        "none"
    };
    put("security", secure);
    put(
        "sni",
        or(
            first(v, &["servername", "sni"]),
            first(tls, &["server_name"]),
        ),
    );
    put("pbk", first(reality, &["public-key", "public_key"]));
    put("sid", first(reality, &["short-id", "short_id"]));
    put(
        "fp",
        or(
            first(v, &["client-fingerprint"]),
            first(&tls["utls"], &["fingerprint"]),
        ),
    );
    let alpn = if clash { &v["alpn"] } else { &tls["alpn"] };
    if let Some(a) = alpn.as_array() {
        put(
            "alpn",
            &a.iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(","),
        )
    }
    let typ = if clash {
        first(v, &["network"])
    } else {
        first(&v["transport"], &["type"])
    };
    let tr = if clash {
        &v[format!("{typ}-opts")]
    } else {
        &v["transport"]
    };
    put("type", typ);
    put("path", first(tr, &["path"]));
    put(
        "host",
        or(
            first(tr, &["host"]),
            first(&tr["headers"], &["host", "Host"]),
        ),
    );
    put(
        "serviceName",
        first(tr, &["grpc-service-name", "service_name"]),
    );
    put("mode", first(tr, &["mode"]));
    stream(&mut out, &params)?;
    Ok(profile(title, out))
}
pub(super) fn xray_other(o: &Value) -> Res<Profile> {
    if !o["proxySettings"]["tag"].is_null()
        || !o["streamSettings"]["sockopt"]["dialerProxy"].is_null()
        || flag(&o["mux"]["enabled"])
    {
        return Err(UNSUP);
    }
    let kind = first(o, &["protocol"]);
    let st = &o["streamSettings"];
    if !matches!(
        first(st, &["network"]),
        "" | "raw" | "tcp" | "ws" | "grpc" | "httpupgrade"
    ) || !matches!(first(st, &["security"]), "" | "none" | "tls")
        || flag(&st["tlsSettings"]["allowInsecure"])
    {
        return Err(UNSUP);
    }
    let nodes = &o["settings"][if kind == "vmess" { "vnext" } else { "servers" }];
    if nodes.as_array().is_none_or(|a| a.len() != 1) {
        return Err(UNSUP);
    }
    let s = &nodes[0];
    let user = &s["users"][0];
    let mut v = json!({"type":kind,"tag":o["tag"],"server":s["address"],"server_port":s["port"],"password":s["password"],
        "method":s["method"],"uuid":user["id"],"alter_id":user["alterId"],"security":user["security"]});
    if kind == "socks" && !user.is_null() {
        v["username"] = user["user"].clone();
        v["password"] = user["pass"].clone()
    }
    if st["security"] == "tls" {
        v["tls"] = json!({"enabled":true,"server_name":st["tlsSettings"]["serverName"],"alpn":st["tlsSettings"]["alpn"]})
    }
    if let Some(t @ ("ws" | "grpc" | "httpupgrade")) = st["network"].as_str() {
        let opts = &st[format!("{t}Settings")];
        v["transport"] = json!({"type":t,"path":opts["path"],"headers":opts["headers"],"host":opts["host"],"service_name":opts["serviceName"]});
    }
    node(&v, false)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clash_list() {
        let raw = r#"mixed-port: 9090
proxies:
  - {name: Berlin, type: trojan, server: example.org, port: 443, password: demo, sni: host.example.org, network: ws, ws-opts: {path: /a}}
  - {name: NY, type: ss, server: ss.invalid, port: 8888, cipher: aes-128-gcm, password: demo}
  - {name: Local, type: socks5, server: 127.0.0.1, port: 9500}
  - {name: Bad, type: trojan, server: bad.invalid, port: 443, password: demo, skip-cert-verify: true}
rules: [MATCH,DIRECT]
"#;
        for data in [raw.to_string(), STANDARD.encode(raw)] {
            let l = parse(&data).unwrap();
            assert_eq!((l.items.len(), l.skipped), (3, 1));
            assert_eq!(l.items[0].out["transport"]["path"], "/a");
            assert!(l.items[1].out.get("rules").is_none());
        }
    }
    #[test]
    fn singbox_and_others() {
        let list = json!({"inbounds":[{"listen":"0.0.0.0"}],"outbounds":[{"type":"direct"},{"type":"trojan","server":"ex.invalid","server_port":443,"password":"demo","tls":{"enabled":true}},{"type":"socks","server":"localhost","server_port":1080,"detour":"chain"},{"protocol":"trojan","settings":{"servers":[{"address":"example.org","port":443,"password":"demo"}]},"streamSettings":{"security":"tls"}}]});
        let v = parse(&list.to_string()).unwrap();
        assert_eq!(v.items.len(), 2);
        assert_eq!(v.skipped, 1);
        assert_eq!(v.items[0].out["tls"]["server_name"], "ex.invalid");
    }
}
