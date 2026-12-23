use base64::{
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD},
    Engine,
};
use percent_encoding::percent_decode_str;
use serde_json::{json, Value};
use std::collections::HashMap;
use url::Url;
mod formats;

pub type Res<T> = Result<T, &'static str>;
const BAD: &str = "Проверьте ключ. Нужна полная ссылка с адресом и портом.";
const UNSUP: &str =
    "Нет поддерживаемых ключей. Нужны ссылки, Base64, Clash YAML, sing-box или Xray JSON.";
pub const LIMIT: usize = 2 * 1024 * 1024;

pub struct Profile {
    pub label: String,
    pub out: Value,
}
pub struct List {
    pub items: Vec<Profile>,
    pub skipped: usize,
}

fn decoded(x: &str) -> Res<String> {
    percent_decode_str(x)
        .decode_utf8()
        .map(|s| s.into_owned())
        .map_err(|_| BAD)
}
fn b64(x: &str) -> Res<String> {
    let s: String = x.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    for e in [STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD] {
        if let Ok(raw) = e.decode(&s) {
            return String::from_utf8(raw).map_err(|_| BAD);
        }
    }
    Err(BAD)
}

pub fn source(raw: &str) -> Res<String> {
    let x = clean(raw);
    // Clipboard text can contain a Markdown hyperlink or an angle-bracket URL.
    let x = if let Some(inner) = x
        .strip_prefix('[')
        .and_then(|v| v.strip_suffix(')'))
        .and_then(|v| v.split_once("]("))
    {
        if inner.0 == inner.1 && inner.1.starts_with("https://") {
            inner.1
        } else {
            x
        }
    } else if let Some(url) = x
        .strip_prefix('<')
        .and_then(|v| v.strip_suffix('>'))
        .filter(|v| v.starts_with("https://"))
    {
        url
    } else {
        x
    };
    if x.get(..8)
        .is_some_and(|v| v.eq_ignore_ascii_case("https://"))
    {
        if x.len() > 65535 || x.chars().any(char::is_whitespace) {
            return Err("Вставьте одну HTTPS-ссылку целиком, без пробелов.");
        }
        return Ok(format!("https://{}", &x[8..]));
    }
    if x.len() > LIMIT || x.is_empty() {
        return Err("Вставьте ключ или HTTPS-ссылку на подписку.");
    }
    if let Some(x) = [
        "happ://add/",
        "v2raytun://import/",
        "v2rayng://install-config?url=",
        "clash://install-config?url=",
        "sing-box://import-remote-profile?url=",
    ]
    .iter()
    .find_map(|prefix| x.strip_prefix(prefix))
    {
        let sub = if x.starts_with("https://") {
            x.to_owned()
        } else {
            decoded(x)?
        };
        return if sub.starts_with("https://") {
            source(&sub)
        } else {
            Err(UNSUP)
        };
    }
    if x.starts_with("happ://crypt") {
        return Err("Нужна обычная HTTPS-подписка. Эта ссылка работает в Happ.");
    }
    if x.starts_with("http://") {
        return Err("Для загрузки подписки требуется HTTPS.");
    }
    Ok(x.to_owned())
}

fn clean(x: &str) -> &str {
    x.trim_matches(|c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '\u{feff}' | '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{2060}' | '\u{2066}'
                    ..='\u{2069}'
            )
    })
}
const NOT_LIST: &str = "В ответе нет списка серверов. Проверьте адрес и срок подписки.";
const TOO_MANY: &str = "Слишком много записей. Максимум 2048.";
pub fn parse(raw: &str) -> Res<List> {
    if raw.len() > LIMIT {
        return Err("Ответ сервера больше 2 МБ.");
    }
    let s = clean(raw);
    if s.is_empty() {
        return Err("Пустой ответ. Проверьте подписку.");
    }
    if formats::is_yaml(s) {
        return formats::yaml(s);
    }
    let decoded;
    let s = if !s.starts_with(['[', '{', '<']) {
        let body = s
            .lines()
            .map(clean)
            .filter(|line| !line.starts_with('#'))
            .collect::<Vec<_>>()
            .join("\n");
        if body.contains("://") {
            s
        } else {
            decoded = b64(&body).map_err(|_| NOT_LIST)?;
            clean(&decoded)
        }
    } else {
        s
    };
    if formats::is_yaml(s) {
        return formats::yaml(s);
    }
    if s.starts_with(['[', '{']) {
        return xray(s);
    }
    if s.starts_with('<') {
        return Err("Получена веб-страница. Нужна прямая ссылка на подписку.");
    }
    if s.starts_with("https://") && s.lines().count() == 1 {
        return Err("Получена ссылка вместо списка. Вставьте прямую ссылку в поле.");
    }
    if s.starts_with("happ://crypt") {
        return Err("Зашифрованная ссылка Happ. Нужна обычная подписка.");
    }
    let mut items = Vec::new();
    let mut skipped = 0;
    let mut last = NOT_LIST;
    for x in s
        .lines()
        .map(clean)
        .filter(|x| !x.is_empty() && !x.starts_with('#') && !x.starts_with("happ://routing/"))
    {
        if items.len() + skipped >= 2048 {
            return Err(TOO_MANY);
        }
        match one(x) {
            Ok(p) => items.push(p),
            Err(e) => {
                last = e;
                skipped += 1;
            }
        }
    }
    if items.is_empty() {
        Err(last)
    } else {
        Ok(List { items, skipped })
    }
}
type Params = HashMap<String, String>;
fn get<'a>(p: &'a Params, k: &str) -> &'a str {
    p.get(k).map(String::as_str).unwrap_or("")
}
fn or<'a>(x: &'a str, y: &'a str) -> &'a str {
    if x.is_empty() {
        y
    } else {
        x
    }
}
fn uuid(x: &str) -> Res<&str> {
    if x.len() == 36
        && x.bytes().enumerate().all(|(i, c)| {
            if [8, 13, 18, 23].contains(&i) {
                c == b'-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
    {
        Ok(x)
    } else {
        Err(BAD)
    }
}
fn profile(label: &str, out: Value) -> Profile {
    let name = label
        .chars()
        .filter(|c| {
            !c.is_control() && !matches!(*c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
        .take(75)
        .collect::<String>();
    let protocol = out["type"].as_str().unwrap_or_default();
    let detail = if protocol == "vless" {
        match out["transport"]["type"].as_str() {
            Some("grpc") => " gRPC",
            Some("xhttp") => " XHTTP",
            Some("ws") => " WS",
            Some("httpupgrade") => " HTTPUpgrade",
            _ if out["tls"]["reality"]["enabled"] == true => " REALITY",
            _ => " TLS",
        }
    } else {
        ""
    };
    let title = if name.trim().is_empty() {
        out["server"].as_str().unwrap_or_default()
    } else {
        name.trim()
    };
    Profile {
        label: format!("{}   ·   {}{}", title, protocol.to_uppercase(), detail),
        out,
    }
}
fn stream(out: &mut Value, p: &Params) -> Res<()> {
    let q = |k: &str| get(p, k);
    if p.values()
        .any(|v| v.len() > 8192 || v.chars().any(char::is_control))
    {
        return Err(BAD);
    }
    if [
        "allowInsecure",
        "insecure",
        "skip-cert-verify",
        "allow_insecure",
    ]
    .iter()
    .any(|k| matches!(q(k).to_ascii_lowercase().as_str(), "1" | "true"))
    {
        return Err("Ключ требует отключить проверку сертификата. Выберите другой сервер.");
    }
    if !matches!(q("headerType"), "" | "none") || !q("ech").is_empty() {
        return Err(UNSUP);
    }
    match q("type") {
        "" | "tcp" | "raw" => (),
        "xhttp" | "splithttp" if out["type"] == "vless" && out["flow"].is_null() => {
            if !matches!(
                q("mode"),
                "" | "auto" | "packet-up" | "stream-up" | "stream-one"
            ) || !matches!(q("extra"), "" | "{}")
            {
                return Err("Профиль XHTTP содержит неподдерживаемые параметры extra или mode.");
            }
            out["transport"] = json!({"type":"xhttp","mode":or(q("mode"),"auto"),"host":q("host"),"path":or(q("path"),"/")});
        }
        "ws" | "httpupgrade" => {
            let mut t = json!({"type":q("type"),"path":or(q("path"),"/")});
            if !q("host").is_empty() {
                if q("type") == "ws" {
                    t["headers"] = json!({"Host":q("host")})
                } else {
                    t["host"] = json!(q("host"))
                }
            }
            out["transport"] = t;
        }
        "grpc" if matches!(q("mode"), "" | "gun") => {
            out["transport"] = json!({"type":"grpc","service_name":q("serviceName")})
        }
        _ => return Err("Транспорт не поддерживается. Выберите TCP, WebSocket или gRPC."),
    }
    let secure = or(
        q("security"),
        if out["type"] == "trojan" || out["type"] == "hysteria2" {
            "tls"
        } else {
            "none"
        },
    );
    if secure == "none" {
        if out["type"] == "trojan" || out["type"] == "hysteria2" || out["type"] == "vless" {
            return Err("Для этого протокола нужен TLS или REALITY.");
        }
        return Ok(());
    }
    if !matches!(secure, "tls" | "reality") {
        return Err(UNSUP);
    }
    let host = or(
        q("sni"),
        or(q("peer"), or(q("host"), out["server"].as_str().ok_or(BAD)?)),
    );
    let mut tls = json!({"enabled":true,"server_name":host});
    if !q("alpn").is_empty() {
        tls["alpn"] = json!(q("alpn").split(',').map(str::trim).collect::<Vec<_>>())
    }
    if secure == "reality" {
        if out["type"] != "vless"
            || URL_SAFE_NO_PAD
                .decode(q("pbk"))
                .map_or(true, |v| v.len() != 32)
            || q("sni").is_empty()
        {
            return Err(BAD);
        }
        tls["reality"] = json!({"enabled":true,"public_key":q("pbk"),"short_id":q("sid")});
    }
    if out["type"] != "hysteria2" && (secure == "reality" || !q("fp").is_empty()) {
        let fingerprint = match q("fp") {
            v @ ("chrome" | "firefox" | "edge" | "safari" | "ios" | "android" | "random"
            | "randomized" | "qq" | "360") => v,
            _ => "chrome",
        };
        tls["utls"] = json!({"enabled":true,"fingerprint":fingerprint});
    }
    out["tls"] = tls;
    Ok(())
}

fn vmess(body: &str) -> Res<Profile> {
    let data: Value =
        serde_json::from_str(&b64(body.split('#').next().ok_or(BAD)?)?).map_err(|_| BAD)?;
    let s = |k: &str| data[k].as_str().unwrap_or("");
    let num = |k: &str| {
        s(k).parse::<u16>()
            .ok()
            .or_else(|| data[k].as_u64()?.try_into().ok())
    };
    if s("add").is_empty()
        || !matches!(s("tls"), "" | "none" | "tls")
        || !matches!(s("type"), "" | "none" | "gun")
    {
        return Err(UNSUP);
    }
    let mut out = json!({"type":"vmess","tag":"proxy","server":s("add"),"server_port":num("port").filter(|x|*x>0).ok_or(BAD)?,"uuid":uuid(s("id"))?,"security":or(s("scy"),"auto"),"alter_id":num("aid").unwrap_or(0)});
    let p = [
        ("type", "net"),
        ("host", "host"),
        ("path", "path"),
        ("security", "tls"),
        ("sni", "sni"),
        ("serviceName", "path"),
        ("alpn", "alpn"),
        ("fp", "fp"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), s(v).to_owned()))
    .collect();
    stream(&mut out, &p)?;
    Ok(profile(s("ps"), out))
}

fn one(x: &str) -> Res<Profile> {
    if x.len() > 32768 || x.chars().any(char::is_control) {
        return Err(BAD);
    }
    if let Some(body) = x.strip_prefix("vmess://") {
        return vmess(body);
    }
    if let Some(body) = x.strip_prefix("ss://") {
        let (raw, label) = body.split_once('#').unwrap_or((body, ""));
        if !raw.contains('@') {
            let plain = b64(raw)?;
            let (user, server) = plain.rsplit_once('@').ok_or(BAD)?;
            if !server.contains(':') || server.contains(['#', '?', '/']) {
                return Err(BAD);
            }
            return uri(&format!(
                "ss://{}@{}#{}",
                URL_SAFE_NO_PAD.encode(user),
                server,
                label
            ));
        }
    }
    uri(x)
}
fn uri(x: &str) -> Res<Profile> {
    let u = Url::parse(x).map_err(|_| BAD)?;
    let kind = match u.scheme() {
        "vless" | "trojan" | "hysteria2" => u.scheme(),
        "hy2" => "hysteria2",
        "ss" => "shadowsocks",
        "socks" | "socks5" => "socks",
        _ => return Err(UNSUP),
    };
    let host = u.host_str().ok_or(BAD)?.trim_matches(['[', ']']);
    let port = u.port().filter(|x| *x > 0).ok_or(BAD)?;
    let mut out = json!({"type":kind,"tag":"proxy","server":host,"server_port":port});
    let mut p = Params::new();
    for (k, v) in u.query_pairs() {
        p.insert(k.into_owned(), v.into_owned());
    }
    let q = |k: &str| get(&p, k);
    let name = decoded(u.fragment().unwrap_or(""))?;
    let user = decoded(u.username())?;
    let pwd = u.password().map(decoded).transpose()?;
    let pass = if let Some(v) = &pwd {
        format!("{user}:{v}")
    } else {
        user.clone()
    };
    if pass.is_empty() && kind != "socks" {
        return Err(BAD);
    }
    match kind {
        "vless" => {
            if !matches!(q("encryption"), "" | "none")
                || !matches!(q("flow"), "" | "xtls-rprx-vision")
            {
                return Err(UNSUP);
            }
            out["uuid"] = json!(uuid(&pass)?);
            if !q("flow").is_empty() {
                out["flow"] = json!(q("flow"))
            }
            out["packet_encoding"] = json!("xudp");
            stream(&mut out, &p)?
        }
        "trojan" => {
            out["password"] = json!(pass);
            stream(&mut out, &p)?
        }
        "hysteria2" => {
            if !q("mport").is_empty() || !q("pinSHA256").is_empty() {
                return Err(UNSUP);
            }
            out["password"] = json!(pass);
            if !q("obfs").is_empty() {
                if q("obfs") != "salamander" || q("obfs-password").is_empty() {
                    return Err(UNSUP);
                }
                out["obfs"] = json!({"type":"salamander","password":q("obfs-password")})
            }
            stream(&mut out, &p)?
        }
        "shadowsocks" => {
            if !q("plugin").is_empty() {
                return Err(UNSUP);
            }
            let plain = if pass.contains(':') {
                pass
            } else {
                b64(&pass)?
            };
            let (method, password) = plain.split_once(':').ok_or(BAD)?;
            if password.is_empty()
                || !matches!(
                    method,
                    "aes-128-gcm"
                        | "aes-192-gcm"
                        | "aes-256-gcm"
                        | "chacha20-ietf-poly1305"
                        | "xchacha20-ietf-poly1305"
                        | "2022-blake3-aes-128-gcm"
                        | "2022-blake3-aes-256-gcm"
                        | "2022-blake3-chacha20-poly1305"
                )
            {
                return Err(UNSUP);
            }
            out["method"] = json!(method);
            out["password"] = json!(password)
        }
        "socks" => {
            if !matches!(q("security"), "" | "none") {
                return Err(UNSUP);
            }
            out["version"] = json!("5");
            if !user.is_empty() {
                let plain = if pwd.is_none() { b64(&user)? } else { pass };
                let (name, password) = plain.split_once(':').ok_or(BAD)?;
                out["username"] = json!(name);
                out["password"] = json!(password)
            }
        }
        _ => return Err(UNSUP),
    }
    Ok(profile(&name, out))
}

// Translate only supported outbound fields. Never run an imported configuration,
// routing rule, plugin, file path, custom DNS, listener or control endpoint.
fn xray(s: &str) -> Res<List> {
    let root: Value = serde_json::from_str(s)
        .map_err(|_| "Повреждён JSON. Проверьте, что загрузился весь файл.")?;
    if root["proxies"].is_array() {
        return formats::clash(&root);
    }
    // A JSON list can contain plain sharing links or Xray profiles. Never fetch
    // URLs found inside an imported document or accept external routing rules.
    let payload = if root.get("outbounds").is_none() {
        ["configs", "links", "servers", "data"]
            .into_iter()
            .find_map(|k| root.get(k).filter(|v| v.is_array()))
            .unwrap_or(&root)
    } else {
        &root
    };
    let docs = payload
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(std::slice::from_ref(payload));
    if docs.len() > 2048 {
        return Err(TOO_MANY);
    }
    let mut list = List {
        items: Vec::new(),
        skipped: 0,
    };
    let mut last = "В JSON нет совместимых серверов.";
    for doc in docs {
        if let Some(link) = doc.as_str() {
            if list.items.len() + list.skipped >= 2048 {
                return Err(TOO_MANY);
            }
            match one(clean(link)) {
                Ok(profile) => list.items.push(profile),
                Err(e) => {
                    last = e;
                    list.skipped += 1;
                }
            }
            continue;
        }
        let outs = match doc["outbounds"].as_array() {
            Some(v) => v.as_slice(),
            None if doc.get("type").is_some() || doc.get("protocol").is_some() => {
                std::slice::from_ref(doc)
            }
            _ => {
                list.skipped += 1;
                continue;
            }
        };
        let mut n = 0;
        for out in outs {
            if list.items.len() + list.skipped >= 2048 {
                return Err(TOO_MANY);
            }
            if out["protocol"] != "vless" {
                if matches!(
                    out["protocol"].as_str(),
                    Some("freedom" | "blackhole" | "dns")
                ) || matches!(
                    out["type"].as_str(),
                    Some("direct" | "block" | "dns" | "urltest" | "selector")
                ) {
                    continue;
                }
                let r = if out.get("type").is_some() {
                    formats::node(out, false)
                } else {
                    formats::xray_other(out)
                };
                match r {
                    Ok(p) => list.items.push(p),
                    Err(e) => {
                        last = e;
                        list.skipped += 1
                    }
                }
                continue;
            }
            let Some(nodes) = out["settings"]["vnext"].as_array() else {
                list.skipped += 1;
                continue;
            };
            for node in nodes {
                let Some(users) = node["users"].as_array() else {
                    list.skipped += 1;
                    continue;
                };
                for user in users {
                    if list.items.len() + list.skipped >= 2048 {
                        return Err(TOO_MANY);
                    }
                    n += 1;
                    let title = doc["remarks"]
                        .as_str()
                        .filter(|t| !t.trim().is_empty())
                        .or_else(|| {
                            out["tag"]
                                .as_str()
                                .filter(|t| !matches!(*t, "" | "proxy" | "out"))
                        })
                        .unwrap_or("VLESS");
                    let label = if n == 1 {
                        title.chars().take(68).collect::<String>()
                    } else {
                        format!("{} · {}", title.chars().take(68).collect::<String>(), n)
                    };
                    match xray_node(out, node, user, &label) {
                        Ok(p) => list.items.push(p),
                        Err(e) => {
                            last = e;
                            list.skipped += 1
                        }
                    }
                }
            }
        }
    }
    if list.items.is_empty() {
        Err(last)
    } else {
        Ok(list)
    }
}
fn xray_node(o: &Value, node: &Value, user: &Value, label: &str) -> Res<Profile> {
    let st = &o["streamSettings"];
    if !o["proxySettings"]["tag"].is_null()
        || !st["sockopt"]["dialerProxy"].is_null()
        || o["mux"]["enabled"] == true
    {
        return Err(UNSUP);
    }
    let addr = node["address"]
        .as_str()
        .ok_or(BAD)?
        .trim()
        .trim_matches(['[', ']']);
    if addr.is_empty()
        || addr.len() > 253
        || addr.chars().any(|c| {
            c.is_control() || c.is_whitespace() || matches!(c, '/' | '@' | '?' | '#' | '\\')
        })
    {
        return Err(BAD);
    }
    let port = node["port"]
        .as_u64()
        .and_then(|p| u16::try_from(p).ok())
        .or_else(|| node["port"].as_str()?.parse::<u16>().ok())
        .filter(|p| *p > 0)
        .ok_or(BAD)?;
    let id = uuid(user["id"].as_str().ok_or(BAD)?)?;
    let flow = user["flow"].as_str().unwrap_or_default();
    if !matches!(flow, "" | "xtls-rprx-vision")
        || !matches!(user["encryption"].as_str(), None | Some("" | "none"))
    {
        return Err(UNSUP);
    }
    let mut out = json!({"type":"vless","tag":"proxy","server":addr,"server_port":port,"uuid":id,"packet_encoding":"xudp"});
    if !flow.is_empty() {
        out["flow"] = json!(flow)
    }
    let security = st["security"].as_str().unwrap_or_default();
    let tls = match security {
        "tls" => &st["tlsSettings"],
        "reality" => &st["realitySettings"],
        _ => return Err("В JSON пропущен VLESS без TLS или REALITY."),
    };
    if tls["allowInsecure"] == true || tls["allowInsecure"] == "true" || tls["allowInsecure"] == 1 {
        return Err("Профиль требует отключить проверку сертификата.");
    }
    let network = st["network"].as_str().unwrap_or("tcp");
    let mut p = Params::new();
    let mut put = |k: &str, v: &Value| {
        if let Some(v) = v.as_str() {
            p.insert(k.to_owned(), v.to_owned());
        }
    };
    put("type", &st["network"]);
    put("security", &st["security"]);
    put("sni", &tls["serverName"]);
    put("fp", &tls["fingerprint"]);
    put("pbk", &tls["publicKey"]);
    put("pbk", &tls["password"]);
    put("sid", &tls["shortId"]);
    match network {
        "tcp" | "raw" => {
            put("headerType", &st["tcpSettings"]["header"]["type"]);
            put("headerType", &st["rawSettings"]["header"]["type"]);
        }
        "ws" | "httpupgrade" => {
            let t = if network == "ws" {
                &st["wsSettings"]
            } else {
                &st["httpupgradeSettings"]
            };
            put("path", &t["path"]);
            put("host", &t["headers"]["Host"]);
            put("host", &t["headers"]["host"]);
            put("host", &t["host"]);
        }
        "xhttp" | "splithttp" => {
            let t = if st["xhttpSettings"].is_object() {
                &st["xhttpSettings"]
            } else {
                &st["splithttpSettings"]
            };
            if t.as_object().is_some_and(|o| {
                o.keys()
                    .any(|k| !matches!(k.as_str(), "host" | "path" | "mode"))
            }) {
                return Err(UNSUP);
            }
            put("path", &t["path"]);
            put("host", &t["host"]);
            put("mode", &t["mode"]);
        }
        "grpc" if st["grpcSettings"]["multiMode"] != true => {
            put("serviceName", &st["grpcSettings"]["serviceName"])
        }
        _ => return Err("Этот транспорт Xray пока не поддерживается. Нужен TCP, WS или gRPC."),
    }
    if let Some(alpn) = tls["alpn"].as_array() {
        p.insert(
            "alpn".into(),
            alpn.iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(","),
        );
    }
    if p.values()
        .any(|v| v.len() > 8192 || v.chars().any(char::is_control))
    {
        return Err(BAD);
    }
    stream(&mut out, &p)?;
    Ok(profile(label, out))
}

pub use crate::policy::build as config;
#[cfg(test)]
pub fn fixture_config(out: &Value, tun: bool, gate: &crate::checks::Gateway) -> Value {
    use crate::policy::{Metadata, Mode, Settings};
    let opts = Settings {
        mode: if tun { Mode::All } else { Mode::Manual },
        ..Default::default()
    };
    config(out, &[], &opts, &Metadata::default(), gate).unwrap()
}
