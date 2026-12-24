//! Optional kill switch built on the Windows Filtering Platform. The session is
//! dynamic: Windows removes every filter when the handle or the process is gone,
//! so a crashed client can never leave the computer without a network.
use super::*;
use windows_sys::{
    core::GUID,
    Win32::{NetworkManagement::WindowsFilteringPlatform::*, System::Rpc::RPC_C_AUTHN_WINNT},
};

const FAILED: &str = "Не удалось включить блокировку интернета. Проверьте службу «Служба базовой фильтрации» или отключите блокировку в настройках.";
const UDP: u8 = 17;
const TCP: u8 = 6;
const ICMP6: u8 = 58;

#[derive(Clone, Debug, PartialEq)]
enum Cond {
    Loopback,
    App(String),
    Proto(u8),
    LocalPort(u16),
    RemotePort(u16),
    Local4([u8; 4], u8),
    Remote4([u8; 4], u8),
    Local6([u16; 8], u8),
    Remote6([u16; 8], u8),
}
use Cond::*;
/// Conditions on the same field are alternatives, different fields must all match.
struct Rule {
    v6: Option<bool>,
    weight: u8,
    permit: bool,
    when: Vec<Cond>,
}
fn rule(v6: Option<bool>, weight: u8, permit: bool, when: &[Cond]) -> Rule {
    Rule {
        v6,
        weight,
        permit,
        when: when.to_vec(),
    }
}
fn rules(mode: Mode, apps: &[String], own: &[String], lan: bool) -> Vec<Rule> {
    const V4: Option<bool> = Some(false);
    const V6: Option<bool> = Some(true);
    let mut out = vec![
        rule(None, 15, true, &[Loopback]),
        // The addresses assigned to the Leto adapter in policy::config.
        rule(V4, 15, true, &[Local4([172, 29, 244, 1], 32)]),
        rule(
            V6,
            15,
            true,
            &[Local6([0xfd68, 0xbf19, 0xce40, 0, 0, 0, 0, 1], 128)],
        ),
    ];
    for app in own {
        out.push(rule(None, 15, true, &[App(app.clone())]));
    }
    if mode == Mode::Except {
        for app in apps {
            out.push(rule(None, 15, true, &[App(app.clone())]));
        }
    }
    // Without address assignment the adapter could not come back after sleep.
    out.push(rule(
        V4,
        14,
        true,
        &[Proto(UDP), LocalPort(68), RemotePort(67)],
    ));
    out.push(rule(
        V6,
        14,
        true,
        &[Proto(UDP), LocalPort(546), RemotePort(547)],
    ));
    // Neighbour discovery: WFP stores the ICMP type in the local port field.
    let mut discovery = vec![Proto(ICMP6)];
    discovery.extend((133..=137).map(LocalPort));
    out.push(rule(V6, 14, true, &discovery));
    if mode != Mode::Only {
        // The router is a LAN address, so DNS has to be refused before LAN is allowed.
        out.push(rule(
            None,
            12,
            false,
            &[Proto(UDP), Proto(TCP), RemotePort(53)],
        ));
    }
    if lan {
        out.push(rule(
            V4,
            10,
            true,
            &[
                Remote4([10, 0, 0, 0], 8),
                Remote4([172, 16, 0, 0], 12),
                Remote4([192, 168, 0, 0], 16),
                Remote4([169, 254, 0, 0], 16),
                Remote4([224, 0, 0, 0], 24),
                Remote4([239, 0, 0, 0], 8),
                Remote4([255, 255, 255, 255], 32),
            ],
        ));
        out.push(rule(
            V6,
            10,
            true,
            &[
                Remote6([0xfe80, 0, 0, 0, 0, 0, 0, 0], 10),
                Remote6([0xfc00, 0, 0, 0, 0, 0, 0, 0], 7),
                Remote6([0xff02, 0, 0, 0, 0, 0, 0, 0], 16),
            ],
        ));
    }
    if mode == Mode::Only {
        for app in apps {
            out.push(rule(None, 1, false, &[App(app.clone())]));
        }
    } else {
        out.push(rule(None, 1, false, &[]));
    }
    out
}

struct AppId(*mut FWP_BYTE_BLOB);
impl AppId {
    fn new(path: &str) -> Res<Self> {
        let mut id = null_mut();
        if unsafe { FwpmGetAppIdFromFileName0(wide(path).as_ptr(), &mut id) } != 0 || id.is_null() {
            return Err(FAILED);
        }
        Ok(Self(id))
    }
}
impl Drop for AppId {
    fn drop(&mut self) {
        unsafe { FwpmFreeMemory0((&mut self.0 as *mut *mut FWP_BYTE_BLOB).cast()) }
    }
}

/// Keeps the data referenced by raw WFP pointers alive until the call returns.
/// Boxes stay in place while the vectors grow.
#[derive(Default)]
#[allow(clippy::vec_box)]
struct Keep {
    apps: Vec<AppId>,
    v4: Vec<Box<FWP_V4_ADDR_AND_MASK>>,
    v6: Vec<Box<FWP_V6_ADDR_AND_MASK>>,
}
impl Keep {
    fn condition(&mut self, cond: &Cond) -> Res<FWPM_FILTER_CONDITION0> {
        let mut out = FWPM_FILTER_CONDITION0 {
            matchType: FWP_MATCH_EQUAL,
            ..unsafe { std::mem::zeroed() }
        };
        let value = &mut out.conditionValue;
        out.fieldKey = match cond {
            Loopback => {
                out.matchType = FWP_MATCH_FLAGS_ALL_SET;
                value.r#type = FWP_UINT32;
                value.Anonymous.uint32 = FWP_CONDITION_FLAG_IS_LOOPBACK;
                FWPM_CONDITION_FLAGS
            }
            App(path) => {
                self.apps.push(AppId::new(path)?);
                value.r#type = FWP_BYTE_BLOB_TYPE;
                value.Anonymous.byteBlob = self.apps[self.apps.len() - 1].0;
                FWPM_CONDITION_ALE_APP_ID
            }
            Proto(n) => {
                value.r#type = FWP_UINT8;
                value.Anonymous.uint8 = *n;
                FWPM_CONDITION_IP_PROTOCOL
            }
            LocalPort(n) | RemotePort(n) => {
                value.r#type = FWP_UINT16;
                value.Anonymous.uint16 = *n;
                if matches!(cond, LocalPort(_)) {
                    FWPM_CONDITION_IP_LOCAL_PORT
                } else {
                    FWPM_CONDITION_IP_REMOTE_PORT
                }
            }
            Local4(addr, bits) | Remote4(addr, bits) => {
                self.v4.push(Box::new(FWP_V4_ADDR_AND_MASK {
                    addr: u32::from_be_bytes(*addr),
                    mask: u32::MAX << (32 - u32::from(*bits)),
                }));
                value.r#type = FWP_V4_ADDR_MASK;
                value.Anonymous.v4AddrMask = &mut **self.v4.last_mut().ok_or(FAILED)?;
                if matches!(cond, Local4(..)) {
                    FWPM_CONDITION_IP_LOCAL_ADDRESS
                } else {
                    FWPM_CONDITION_IP_REMOTE_ADDRESS
                }
            }
            Local6(addr, bits) | Remote6(addr, bits) => {
                self.v6.push(Box::new(FWP_V6_ADDR_AND_MASK {
                    addr: std::net::Ipv6Addr::from(*addr).octets(),
                    prefixLength: *bits,
                }));
                value.r#type = FWP_V6_ADDR_MASK;
                value.Anonymous.v6AddrMask = &mut **self.v6.last_mut().ok_or(FAILED)?;
                if matches!(cond, Local6(..)) {
                    FWPM_CONDITION_IP_LOCAL_ADDRESS
                } else {
                    FWPM_CONDITION_IP_REMOTE_ADDRESS
                }
            }
        };
        Ok(out)
    }
}

pub(super) struct Lock(HANDLE);
impl Drop for Lock {
    fn drop(&mut self) {
        unsafe {
            FwpmEngineClose0(self.0);
        }
    }
}
impl Lock {
    pub(super) fn new(opts: &Settings, own: &[String]) -> Res<Self> {
        let ok = |code: u32| if code == 0 { Ok(()) } else { Err(FAILED) };
        let mut name = wide("Лето · блокировка интернета без VPN");
        let mut key = [0u8; 16];
        getrandom::fill(&mut key).map_err(|_| FAILED)?;
        let key = GUID::from_u128(u128::from_ne_bytes(key));
        // A program that was removed cannot send anything, and it has no app id.
        let apps: Vec<String> = opts
            .apps
            .iter()
            .filter(|p| std::path::Path::new(p).exists())
            .cloned()
            .collect();
        unsafe {
            let mut session: FWPM_SESSION0 = std::mem::zeroed();
            session.displayData.name = name.as_mut_ptr();
            session.flags = FWPM_SESSION_FLAG_DYNAMIC;
            let mut handle = null_mut();
            ok(FwpmEngineOpen0(
                null(),
                RPC_C_AUTHN_WINNT,
                null(),
                &session,
                &mut handle,
            ))?;
            let lock = Self(handle);
            // Closing the session rolls an unfinished transaction back.
            ok(FwpmTransactionBegin0(handle, 0))?;
            let mut sublayer: FWPM_SUBLAYER0 = std::mem::zeroed();
            sublayer.subLayerKey = key;
            sublayer.displayData.name = name.as_mut_ptr();
            sublayer.weight = u16::MAX;
            ok(FwpmSubLayerAdd0(handle, &sublayer, null_mut()))?;
            for rule in rules(opts.mode, &apps, own, opts.lan) {
                let mut keep = Keep::default();
                let mut when = rule
                    .when
                    .iter()
                    .map(|c| keep.condition(c))
                    .collect::<Res<Vec<_>>>()?;
                for (v6, layer) in [
                    (false, FWPM_LAYER_ALE_AUTH_CONNECT_V4),
                    (false, FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V4),
                    (true, FWPM_LAYER_ALE_AUTH_CONNECT_V6),
                    (true, FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V6),
                ] {
                    if rule.v6.is_some_and(|only| only != v6) {
                        continue;
                    }
                    let mut filter: FWPM_FILTER0 = std::mem::zeroed();
                    filter.displayData.name = name.as_mut_ptr();
                    filter.layerKey = layer;
                    filter.subLayerKey = key;
                    filter.weight.r#type = FWP_UINT8;
                    filter.weight.Anonymous.uint8 = rule.weight;
                    filter.numFilterConditions = when.len() as u32;
                    filter.filterCondition = if when.is_empty() {
                        null_mut()
                    } else {
                        when.as_mut_ptr()
                    };
                    filter.action.r#type = if rule.permit {
                        FWP_ACTION_PERMIT
                    } else {
                        FWP_ACTION_BLOCK
                    };
                    ok(FwpmFilterAdd0(handle, &filter, null_mut(), null_mut()))?;
                }
            }
            ok(FwpmTransactionCommit0(handle))?;
            Ok(lock)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::IpAddr;
    struct Packet {
        app: &'static str,
        local: IpAddr,
        remote: IpAddr,
        proto: u8,
        ports: (u16, u16),
    }
    fn packet(app: &'static str, local: &str, remote: &str, port: u16) -> Packet {
        Packet {
            app,
            local: local.parse().unwrap(),
            remote: remote.parse().unwrap(),
            proto: TCP,
            ports: (50000, port),
        }
    }
    fn prefix(ip: IpAddr, net: IpAddr, bits: u8) -> bool {
        match (ip, net) {
            (IpAddr::V4(a), IpAddr::V4(b)) => (a.to_bits() ^ b.to_bits()) >> (32 - bits) == 0,
            (IpAddr::V6(a), IpAddr::V6(b)) => (a.to_bits() ^ b.to_bits()) >> (128 - bits) == 0,
            _ => false,
        }
    }
    fn hit(c: &Cond, p: &Packet) -> bool {
        match c {
            Loopback => p.remote.is_loopback(),
            App(a) => a == p.app,
            Proto(n) => *n == p.proto,
            LocalPort(n) => *n == p.ports.0,
            RemotePort(n) => *n == p.ports.1,
            Local4(a, n) => prefix(p.local, IpAddr::from(*a), *n),
            Remote4(a, n) => prefix(p.remote, IpAddr::from(*a), *n),
            Local6(a, n) => prefix(p.local, IpAddr::from(*a), *n),
            Remote6(a, n) => prefix(p.remote, IpAddr::from(*a), *n),
        }
    }
    fn passes(set: &[Rule], p: &Packet) -> bool {
        let matches = |r: &&Rule| {
            r.v6.is_none_or(|v| v == p.remote.is_ipv6())
                && r.when.iter().all(|c| {
                    r.when.iter().any(|x| {
                        std::mem::discriminant(x) == std::mem::discriminant(c) && hit(x, p)
                    })
                })
        };
        set.iter()
            .filter(matches)
            .max_by_key(|r| r.weight)
            .is_none_or(|r| r.permit)
    }
    const WIFI: &str = "192.168.1.20";
    const TUN: &str = "172.29.244.1";
    fn set(mode: Mode, lan: bool) -> Vec<Rule> {
        rules(mode, &["app".into()], &["core".into()], lan)
    }
    #[test]
    fn only_the_tunnel_and_its_core_reach_the_internet() {
        let r = set(Mode::All, true);
        assert!(!passes(&r, &packet("web", WIFI, "93.184.216.34", 443)));
        assert!(!passes(
            &r,
            &packet("web", "2a00:1::5", "2606:4700::1111", 443)
        ));
        assert!(passes(&r, &packet("web", TUN, "93.184.216.34", 443)));
        assert!(passes(
            &r,
            &packet("web", "fd68:bf19:ce40::1", "2606:4700::1111", 443)
        ));
        assert!(passes(&r, &packet("core", WIFI, "93.184.216.34", 443)));
        assert!(passes(&r, &packet("core", WIFI, "192.168.1.1", 53)));
        assert!(passes(&r, &packet("web", "127.0.0.1", "127.0.0.1", 20808)));
    }
    #[test]
    fn local_network_follows_its_setting_without_leaking_dns() {
        let printer = packet("web", WIFI, "192.168.1.9", 9100);
        let router = packet("web", WIFI, "192.168.1.1", 53);
        assert!(passes(&set(Mode::All, true), &printer));
        assert!(!passes(&set(Mode::All, false), &printer));
        assert!(!passes(&set(Mode::All, true), &router));
        let mut lease = packet("svc", "0.0.0.0", "255.255.255.255", 67);
        lease.proto = UDP;
        lease.ports.0 = 68;
        assert!(passes(&set(Mode::All, false), &lease));
        let mut hello = packet("svc", "fe80::5", "ff02::1", 0);
        hello.proto = ICMP6;
        hello.ports.0 = 135;
        assert!(passes(&set(Mode::All, false), &hello));
        hello.ports.0 = 128;
        assert!(!passes(&set(Mode::All, false), &hello));
    }
    #[test]
    #[ignore = "Run as administrator: installs real filters for the test program only"]
    fn windows_accepts_every_rule() {
        let own = [std::env::current_exe().unwrap().display().to_string()];
        let opts = Settings {
            mode: Mode::Only,
            apps: own.to_vec(),
            ..Default::default()
        };
        let first = Lock::new(&opts, &own).unwrap();
        let second = Lock::new(&opts, &own).unwrap();
        drop(first);
        drop(second);
    }
    #[test]
    fn split_modes_keep_their_direct_programs_online() {
        let chosen = packet("app", WIFI, "93.184.216.34", 443);
        let other = packet("web", WIFI, "93.184.216.34", 443);
        let only = set(Mode::Only, true);
        assert!(!passes(&only, &chosen));
        assert!(passes(&only, &other));
        let except = set(Mode::Except, true);
        assert!(passes(&except, &chosen));
        assert!(!passes(&except, &other));
    }
}
