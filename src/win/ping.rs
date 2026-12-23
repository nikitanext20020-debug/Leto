use super::*;
use crate::servers::PingStats;
use std::{
    collections::{BTreeMap, HashMap},
    net::{IpAddr, Ipv4Addr, ToSocketAddrs},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, OnceLock,
    },
};
use windows_sys::Win32::{NetworkManagement::IpHelper::*, Networking::WinSock::*};

const ICMP_TIMEOUT_MS: u32 = 450;
const TCP_TIMEOUT_MS: u32 = 650;
const QUIC_TIMEOUT_MS: u32 = 450;
/// A lost first packet must not mark a working or distant server as dead.
const RETRY_TIMEOUT_MS: u32 = 650;
const SLICE_US: i32 = 45_000;
use crate::checks::ping::{Method, Options};

#[derive(Clone, Copy)]
struct Bypass {
    if_index: u32,
    src_v4: Ipv4Addr,
}

fn ensure_wsa() {
    static WSA: OnceLock<()> = OnceLock::new();
    WSA.get_or_init(|| unsafe {
        let mut data = WSADATA::default();
        let _ = WSAStartup(0x0202, &mut data);
    });
}

/// Protect an already running Leto session, including another portable
/// version. Read-only adapter query, no process termination or route changes.
pub(super) fn leto_tun_active() -> bool {
    use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    let mut row = MIB_IF_ROW2::default();
    unsafe {
        ConvertInterfaceAliasToLuid(w!("Leto"), &mut row.InterfaceLuid) == ERROR_SUCCESS
            && GetIfEntry2(&mut row) == ERROR_SUCCESS
            && row.OperStatus == IfOperStatusUp
    }
}

/// Detect the active physical default-gateway IPv4 interface via the OS routing
/// and address tables so probes measure true direct server latency even while
/// the Leto TUN adapter (172.29.244.1/30) is up.
fn detect_physical_bypass() -> Option<Bypass> {
    ensure_wsa();
    unsafe {
        let mut addr_sz = 16384u32;
        let mut addr_buf = vec![0u32; (addr_sz as usize).div_ceil(4)];
        let mut rc = GetIpAddrTable(addr_buf.as_mut_ptr().cast(), &mut addr_sz, 0);
        if rc == ERROR_INSUFFICIENT_BUFFER && addr_sz <= 512 * 1024 {
            addr_buf.resize((addr_sz as usize).div_ceil(4), 0);
            rc = GetIpAddrTable(addr_buf.as_mut_ptr().cast(), &mut addr_sz, 0);
        }
        if rc != ERROR_SUCCESS {
            return None;
        }
        let addr_tbl = &*addr_buf.as_ptr().cast::<MIB_IPADDRTABLE>();
        let addr_rows =
            std::slice::from_raw_parts(addr_tbl.table.as_ptr(), addr_tbl.dwNumEntries as usize);
        let mut by_if = BTreeMap::<u32, Ipv4Addr>::new();
        for row in addr_rows {
            if u32::from(row.wType) & (MIB_IPADDR_DELETED | MIB_IPADDR_DISCONNECTED) != 0 {
                continue;
            }
            let ip = Ipv4Addr::from(row.dwAddr.to_ne_bytes());
            let oct = ip.octets();
            if ip.is_loopback()
                || ip.is_unspecified()
                || ip.is_link_local()
                || (oct[0] == 172 && oct[1] == 29 && oct[2] == 244)
            {
                continue;
            }
            by_if.entry(row.dwIndex).or_insert(ip);
        }
        if by_if.is_empty() {
            return None;
        }

        let mut fwd_sz = 32768u32;
        let mut fwd_buf = vec![0u32; (fwd_sz as usize).div_ceil(4)];
        let mut frc = GetIpForwardTable(fwd_buf.as_mut_ptr().cast(), &mut fwd_sz, 0);
        if frc == ERROR_INSUFFICIENT_BUFFER && fwd_sz <= 1024 * 1024 {
            fwd_buf.resize((fwd_sz as usize).div_ceil(4), 0);
            frc = GetIpForwardTable(fwd_buf.as_mut_ptr().cast(), &mut fwd_sz, 0);
        }
        if frc != ERROR_SUCCESS {
            return None;
        }
        let fwd_tbl = &*fwd_buf.as_ptr().cast::<MIB_IPFORWARDTABLE>();
        let fwd_rows =
            std::slice::from_raw_parts(fwd_tbl.table.as_ptr(), fwd_tbl.dwNumEntries as usize);
        // Prefer lowest-metric default route (0.0.0.0/0) on a physical (non-Leto) interface.
        fwd_rows
            .iter()
            .filter_map(|r| {
                if r.dwForwardDest != 0 || r.dwForwardMask != 0 {
                    return None;
                }
                let hop = Ipv4Addr::from(r.dwForwardNextHop.to_ne_bytes()).octets();
                if hop[0] == 172 && hop[1] == 29 && hop[2] == 244 {
                    return None;
                }
                let src_v4 = *by_if.get(&r.dwForwardIfIndex)?;
                Some((
                    r.dwForwardMetric1,
                    Bypass {
                        if_index: r.dwForwardIfIndex,
                        src_v4,
                    },
                ))
            })
            .min_by_key(|(metric, _)| *metric)
            .map(|(_, b)| b)
    }
}

struct Sock(SOCKET);
impl Drop for Sock {
    fn drop(&mut self) {
        if self.0 != INVALID_SOCKET {
            unsafe {
                closesocket(self.0);
            }
        }
    }
}

unsafe fn bind_bypass(sock: SOCKET, dst: IpAddr, bypass: Option<Bypass>) -> bool {
    let (IpAddr::V4(v4), Some(b)) = (dst, bypass) else {
        return true;
    };
    if v4.is_loopback() {
        return true;
    }
    // Windows IPv4 IP_UNICAST_IF requires network byte order interface index.
    let idx_nbo = b.if_index.to_be();
    if setsockopt(
        sock,
        IPPROTO_IP,
        IP_UNICAST_IF,
        (&idx_nbo as *const u32).cast(),
        4,
    ) != 0
    {
        return false;
    }
    let local = SOCKADDR_IN {
        sin_family: AF_INET,
        sin_port: 0,
        sin_addr: IN_ADDR {
            S_un: IN_ADDR_0 {
                S_addr: u32::from_ne_bytes(b.src_v4.octets()),
            },
        },
        sin_zero: [0; 8],
    };
    bind(
        sock,
        (&local as *const SOCKADDR_IN).cast(),
        std::mem::size_of::<SOCKADDR_IN>() as i32,
    ) == 0
}

fn echo_once(addr: IpAddr, timeout_ms: u32, bypass: Option<Bypass>) -> Option<u32> {
    let mut reply = [0u64; 128];
    let size = std::mem::size_of_val(&reply) as u32;
    let buf = reply.as_mut_ptr().cast();
    let data = b"Leto";
    unsafe {
        let h = if addr.is_ipv4() {
            IcmpCreateFile()
        } else {
            Icmp6CreateFile()
        };
        if h == INVALID_HANDLE_VALUE || h.is_null() {
            return None;
        }
        let start = Instant::now();
        let result = match addr {
            IpAddr::V4(a) => {
                let dst = u32::from_ne_bytes(a.octets());
                let count = if let Some(b) = bypass.filter(|_| !a.is_loopback()) {
                    IcmpSendEcho2Ex(
                        h,
                        null_mut(),
                        None,
                        null(),
                        u32::from_ne_bytes(b.src_v4.octets()),
                        dst,
                        data.as_ptr().cast(),
                        4,
                        null(),
                        buf,
                        size,
                        timeout_ms,
                    )
                } else {
                    IcmpSendEcho(
                        h,
                        dst,
                        data.as_ptr().cast(),
                        4,
                        null(),
                        buf,
                        size,
                        timeout_ms,
                    )
                };
                let elapsed = start.elapsed().as_millis() as u32;
                let r = &*buf.cast::<ICMP_ECHO_REPLY>();
                (count > 0 && r.Status == 0).then(|| {
                    if r.RoundTripTime > 0 {
                        r.RoundTripTime
                    } else {
                        elapsed.min(timeout_ms)
                    }
                })
            }
            IpAddr::V6(a) => {
                let src = SOCKADDR_IN6 {
                    sin6_family: AF_INET6,
                    ..Default::default()
                };
                let mut dst = src;
                dst.sin6_addr.u.Byte = a.octets();
                let count = Icmp6SendEcho2(
                    h,
                    null_mut(),
                    None,
                    null(),
                    &src,
                    &dst,
                    data.as_ptr().cast(),
                    4,
                    null(),
                    buf,
                    size,
                    timeout_ms,
                );
                let elapsed = start.elapsed().as_millis() as u32;
                let r = &*buf.cast::<ICMPV6_ECHO_REPLY_LH>();
                (count > 0 && r.Status == 0).then(|| {
                    if r.RoundTripTime > 0 {
                        r.RoundTripTime
                    } else {
                        elapsed.min(timeout_ms)
                    }
                })
            }
        };
        IcmpCloseHandle(h);
        result
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TcpAttempt {
    Connected(u32),
    Refused,
    Timeout,
}

fn tcp_once(
    ip: IpAddr,
    port: u16,
    timeout_ms: u32,
    bypass: Option<Bypass>,
    cancel: &AtomicBool,
) -> TcpAttempt {
    ensure_wsa();
    unsafe {
        let af = if ip.is_ipv4() {
            AF_INET as i32
        } else {
            AF_INET6 as i32
        };
        let raw = socket(af, SOCK_STREAM, IPPROTO_TCP);
        if raw == INVALID_SOCKET {
            return TcpAttempt::Timeout;
        }
        let sock = Sock(raw);
        if !bind_bypass(sock.0, ip, bypass) {
            return TcpAttempt::Timeout;
        }
        // Disable Windows kernel SYN-on-RST delay (SIO_TCP_INITIAL_RTO) so closed
        // ports fail with WSAECONNREFUSED in 1 RTT instead of waiting 2 seconds.
        let rto = TCP_INITIAL_RTO_PARAMETERS {
            Rtt: u16::MAX,
            MaxSynRetransmissions: TCP_INITIAL_RTO_NO_SYN_RETRANSMISSIONS as u8,
        };
        let mut out_bytes = 0u32;
        let _ = WSAIoctl(
            sock.0,
            SIO_TCP_INITIAL_RTO,
            (&rto as *const TCP_INITIAL_RTO_PARAMETERS).cast(),
            std::mem::size_of::<TCP_INITIAL_RTO_PARAMETERS>() as u32,
            null_mut(),
            0,
            &mut out_bytes,
            null_mut(),
            None,
        );
        let mut nb = 1u32;
        if ioctlsocket(sock.0, FIONBIO, &mut nb) != 0 {
            return TcpAttempt::Timeout;
        }
        let start = Instant::now();
        let rc = match ip {
            IpAddr::V4(v4) => {
                let sa = SOCKADDR_IN {
                    sin_family: AF_INET,
                    sin_port: port.to_be(),
                    sin_addr: IN_ADDR {
                        S_un: IN_ADDR_0 {
                            S_addr: u32::from_ne_bytes(v4.octets()),
                        },
                    },
                    sin_zero: [0; 8],
                };
                connect(
                    sock.0,
                    (&sa as *const SOCKADDR_IN).cast(),
                    std::mem::size_of::<SOCKADDR_IN>() as i32,
                )
            }
            IpAddr::V6(v6) => {
                let mut sa = SOCKADDR_IN6 {
                    sin6_family: AF_INET6,
                    sin6_port: port.to_be(),
                    ..Default::default()
                };
                sa.sin6_addr.u.Byte = v6.octets();
                connect(
                    sock.0,
                    (&sa as *const SOCKADDR_IN6).cast(),
                    std::mem::size_of::<SOCKADDR_IN6>() as i32,
                )
            }
        };
        if rc == 0 {
            return TcpAttempt::Connected(start.elapsed().as_millis() as u32);
        }
        let err = WSAGetLastError();
        if err == WSAECONNREFUSED {
            return TcpAttempt::Refused;
        }
        if err != WSAEWOULDBLOCK {
            return TcpAttempt::Timeout;
        }
        let limit = Duration::from_millis(u64::from(timeout_ms));
        while !cancel.load(Ordering::Relaxed) && start.elapsed() < limit {
            let mut wfds = FD_SET {
                fd_count: 1,
                fd_array: [sock.0; 64],
            };
            let mut efds = wfds;
            let tv = TIMEVAL {
                tv_sec: 0,
                tv_usec: SLICE_US,
            };
            let ready = select(0, null_mut(), &mut wfds, &mut efds, &tv);
            if ready < 0 {
                return TcpAttempt::Timeout;
            }
            if ready > 0 {
                let mut so_err = 0i32;
                let mut len = 4i32;
                if getsockopt(
                    sock.0,
                    SOL_SOCKET,
                    SO_ERROR,
                    (&mut so_err as *mut i32).cast(),
                    &mut len,
                ) != 0
                {
                    return TcpAttempt::Timeout;
                }
                return match so_err {
                    0 => TcpAttempt::Connected(start.elapsed().as_millis() as u32),
                    x if x == WSAECONNREFUSED => TcpAttempt::Refused,
                    _ => TcpAttempt::Timeout,
                };
            }
        }
        TcpAttempt::Timeout
    }
}

/// Build an RFC 9000 Section 6 QUIC Version Negotiation probe (1200 bytes,
/// grease version 0x1a2a3a4a, zero credentials/SNI). Any QUIC listener
/// (Hysteria2) replies statelessly in 1 RTT even when ICMP is firewalled.
fn build_quic_vn_probe(cid: &[u8; 8]) -> [u8; 1200] {
    let mut pkt = [0u8; 1200];
    pkt[0] = 0xc0; // Long Header + Fixed Bit
    pkt[1..5].copy_from_slice(&[0x1a, 0x2a, 0x3a, 0x4a]);
    pkt[5] = 8; // DCID len
    pkt[6..14].copy_from_slice(cid);
    pkt[14] = 0; // SCID len
    pkt
}

fn is_quic_vn_reply(buf: &[u8], cid: &[u8; 8]) -> bool {
    if buf.len() < 15 || (buf[0] & 0x80) == 0 || buf[1..5] != [0, 0, 0, 0] {
        return false;
    }
    let dcid_len = buf[5] as usize;
    if 6 + dcid_len >= buf.len() {
        return false;
    }
    if dcid_len == 8 && &buf[6..14] == cid {
        return true;
    }
    let scid_off = 6 + dcid_len;
    let scid_len = buf[scid_off] as usize;
    scid_len == 8 && buf.len() >= scid_off + 1 + 8 && &buf[scid_off + 1..scid_off + 9] == cid
}

fn quic_once(
    ip: IpAddr,
    port: u16,
    timeout_ms: u32,
    bypass: Option<Bypass>,
    cancel: &AtomicBool,
) -> Option<u32> {
    ensure_wsa();
    let mut cid = [0u8; 8];
    if getrandom::fill(&mut cid).is_err() {
        return None;
    }
    let pkt = build_quic_vn_probe(&cid);
    unsafe {
        let af = if ip.is_ipv4() {
            AF_INET as i32
        } else {
            AF_INET6 as i32
        };
        let raw = socket(af, SOCK_DGRAM, IPPROTO_UDP);
        if raw == INVALID_SOCKET {
            return None;
        }
        let sock = Sock(raw);
        if !bind_bypass(sock.0, ip, bypass) {
            return None;
        }
        let mut nb = 1u32;
        if ioctlsocket(sock.0, FIONBIO, &mut nb) != 0 {
            return None;
        }
        let start = Instant::now();
        let sent = match ip {
            IpAddr::V4(v4) => {
                let sa = SOCKADDR_IN {
                    sin_family: AF_INET,
                    sin_port: port.to_be(),
                    sin_addr: IN_ADDR {
                        S_un: IN_ADDR_0 {
                            S_addr: u32::from_ne_bytes(v4.octets()),
                        },
                    },
                    sin_zero: [0; 8],
                };
                sendto(
                    sock.0,
                    pkt.as_ptr(),
                    pkt.len() as i32,
                    0,
                    (&sa as *const SOCKADDR_IN).cast(),
                    std::mem::size_of::<SOCKADDR_IN>() as i32,
                )
            }
            IpAddr::V6(v6) => {
                let mut sa = SOCKADDR_IN6 {
                    sin6_family: AF_INET6,
                    sin6_port: port.to_be(),
                    ..Default::default()
                };
                sa.sin6_addr.u.Byte = v6.octets();
                sendto(
                    sock.0,
                    pkt.as_ptr(),
                    pkt.len() as i32,
                    0,
                    (&sa as *const SOCKADDR_IN6).cast(),
                    std::mem::size_of::<SOCKADDR_IN6>() as i32,
                )
            }
        };
        if sent <= 0 {
            return None;
        }
        let limit = Duration::from_millis(u64::from(timeout_ms));
        let mut buf = [0u8; 1500];
        while !cancel.load(Ordering::Relaxed) && start.elapsed() < limit {
            let mut rfds = FD_SET {
                fd_count: 1,
                fd_array: [sock.0; 64],
            };
            let tv = TIMEVAL {
                tv_sec: 0,
                tv_usec: SLICE_US,
            };
            let ready = select(0, &mut rfds, null_mut(), null_mut(), &tv);
            if ready < 0 {
                return None;
            }
            if ready > 0 {
                let n = recvfrom(
                    sock.0,
                    buf.as_mut_ptr(),
                    buf.len() as i32,
                    0,
                    null_mut(),
                    null_mut(),
                );
                if n > 0 && is_quic_vn_reply(&buf[..n as usize], &cid) {
                    return Some(start.elapsed().as_millis() as u32);
                }
            }
        }
        None
    }
}

fn resolve(host: &str) -> Option<IpAddr> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return (!ip.is_multicast()
            && !ip.is_unspecified()
            && !matches!(ip, IpAddr::V4(a) if a.is_broadcast()))
        .then_some(ip);
    }
    let ips = (host, 0)
        .to_socket_addrs()
        .ok()?
        .map(|a| a.ip())
        .filter(|ip| {
            !ip.is_multicast()
                && !ip.is_unspecified()
                && !matches!(ip, IpAddr::V4(a) if a.is_broadcast())
        })
        .collect::<Vec<_>>();

    ips.iter()
        .find(|ip| ip.is_ipv4())
        .or_else(|| ips.first())
        .copied()
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum ProbeKind {
    Tcp(u16),
    Hysteria2(Option<u16>),
    NoPort,
    Icmp,
}

fn measure_tcp(
    ip: IpAddr,
    port: u16,
    bypass: Option<Bypass>,
    cancel: &AtomicBool,
) -> (Delay, PingStats) {
    match tcp_once(ip, port, TCP_TIMEOUT_MS, bypass, cancel) {
        TcpAttempt::Refused => (
            Delay::Refused,
            PingStats {
                sent: 1,
                lost: 1,
                ..Default::default()
            },
        ),
        TcpAttempt::Connected(t1) => {
            let mut samples = vec![t1];
            let follow_timeout =
                (t1.saturating_mul(3).saturating_add(150)).clamp(250, TCP_TIMEOUT_MS);
            let mut sent = 1u8;
            for _ in 0..2 {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                sent += 1;
                if let TcpAttempt::Connected(t) = tcp_once(ip, port, follow_timeout, bypass, cancel)
                {
                    samples.push(t);
                }
            }
            let (median, stats) = PingStats::from_samples(&samples, sent);
            (Delay::Tcp(median), stats)
        }
        TcpAttempt::Timeout => {
            if cancel.load(Ordering::Relaxed) {
                return (Delay::Failed, PingStats::default());
            }
            match tcp_once(ip, port, 450, bypass, cancel) {
                TcpAttempt::Connected(t2) => {
                    let (_, stats) = PingStats::from_samples(&[t2], 2);
                    (Delay::Tcp(t2), stats)
                }
                TcpAttempt::Refused => (
                    Delay::Refused,
                    PingStats {
                        sent: 2,
                        lost: 2,
                        ..Default::default()
                    },
                ),
                TcpAttempt::Timeout => (
                    Delay::Failed,
                    PingStats {
                        sent: 2,
                        lost: 2,
                        ..Default::default()
                    },
                ),
            }
        }
    }
}

fn sample_echo(
    mut probe: impl FnMut(u32) -> Option<u32>,
    timeout: u32,
    retry: bool,
    cancel: &AtomicBool,
) -> Option<(u32, PingStats)> {
    let mut sent = 1u8;
    let first = probe(timeout).or_else(|| {
        if !retry || cancel.load(Ordering::Relaxed) {
            return None;
        }
        sent += 1;
        probe(RETRY_TIMEOUT_MS)
    })?;
    let mut samples = vec![first];
    let follow = (first.saturating_mul(3).saturating_add(140)).clamp(220, RETRY_TIMEOUT_MS);
    for _ in 0..2 {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        sent += 1;
        if let Some(t) = probe(follow) {
            samples.push(t);
        }
    }
    Some(PingStats::from_samples(&samples, sent))
}

fn measure_icmp(
    ip: IpAddr,
    bypass: Option<Bypass>,
    retry: bool,
    cancel: &AtomicBool,
) -> Option<(u32, PingStats)> {
    sample_echo(
        |timeout| echo_once(ip, timeout, bypass),
        ICMP_TIMEOUT_MS,
        retry,
        cancel,
    )
}

fn measure_quic(
    ip: IpAddr,
    port: u16,
    bypass: Option<Bypass>,
    cancel: &AtomicBool,
) -> Option<(u32, PingStats)> {
    sample_echo(
        |timeout| quic_once(ip, port, timeout, bypass, cancel),
        QUIC_TIMEOUT_MS,
        true,
        cancel,
    )
}

pub struct Reply {
    pub ids: Vec<usize>,
    pub ip: Option<IpAddr>,
    pub delay: Delay,
    pub stats: PingStats,
}
pub struct Batch {
    pub inbox: crate::mail::Inbox<Option<Reply>>,
    pub waves: Vec<Vec<usize>>,
    cancel: Arc<AtomicBool>,
}
impl Drop for Batch {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

fn pause_wave(cancel: &AtomicBool) {
    for _ in 0..3 {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        thread::sleep(Duration::from_millis(15));
    }
}

pub fn begin(
    items: &[profile::Profile],
    scope: &[usize],
    opts: &Options,
    bypass_tun: bool,
    wake: crate::mail::Wake,
) -> Batch {
    type SharedDns = Arc<OnceLock<Option<IpAddr>>>;
    type SharedIcmp = Arc<OnceLock<Option<(u32, PingStats)>>>;
    type DirectJob = (Arc<str>, SharedDns, SharedIcmp, ProbeKind, Vec<usize>);

    let limit = opts.workers.clamp(1, 12);
    let mut host_shared = HashMap::<String, (Arc<str>, SharedDns, SharedIcmp)>::new();
    let mut job_index = HashMap::<(String, ProbeKind), usize>::new();
    let mut jobs = Vec::<DirectJob>::new();

    // Preserve first-appearance order from `scope` so visible rows are probed in the
    // earliest batches, while still sharing DNS and host-level ICMP across same-host entries.
    for &i in scope {
        let p = &items[i];
        let host_key = p.out["server"].as_str().unwrap_or_default().to_lowercase();
        let raw_port = p.out["server_port"]
            .as_u64()
            .and_then(|v| u16::try_from(v).ok());
        let kind = if opts.method == Method::Icmp {
            ProbeKind::Icmp
        } else if opts.method == Method::Auto && p.out["type"] == "hysteria2" {
            ProbeKind::Hysteria2(raw_port)
        } else if let Some(port) = raw_port {
            ProbeKind::Tcp(port)
        } else if opts.method == Method::Tcp {
            ProbeKind::NoPort
        } else {
            ProbeKind::Icmp
        };
        if let Some(&idx) = job_index.get(&(host_key.clone(), kind)) {
            jobs[idx].4.push(i);
        } else {
            let (host, dns_once, icmp_once) = host_shared
                .entry(host_key.clone())
                .or_insert_with(|| {
                    (
                        host_key.clone().into(),
                        Arc::new(OnceLock::new()),
                        Arc::new(OnceLock::new()),
                    )
                })
                .clone();
            let idx = jobs.len();
            jobs.push((host, dns_once, icmp_once, kind, vec![i]));
            job_index.insert((host_key, kind), idx);
        }
    }
    let waves = jobs
        .chunks(limit)
        .map(|chunk| chunk.iter().flat_map(|job| job.4.iter().copied()).collect())
        .collect::<Vec<Vec<usize>>>();
    let total_waves = waves.len();
    let (tx, inbox) = crate::mail::channel(wake);
    let cancel = Arc::new(AtomicBool::new(false));
    let cancelled = cancel.clone();
    thread::spawn(move || {
        let bypass = if bypass_tun {
            detect_physical_bypass()
        } else {
            None
        };
        let start = Instant::now();
        let run_job = |job: &DirectJob| {
            if cancelled.load(Ordering::Relaxed) || start.elapsed() >= Duration::from_secs(90) {
                return;
            }
            let (host, dns_once, icmp_once, kind, ids) = job;
            let ip = *dns_once.get_or_init(|| {
                if cancelled.load(Ordering::Relaxed) {
                    None
                } else {
                    resolve(host)
                }
            });
            if cancelled.load(Ordering::Relaxed) || start.elapsed() >= Duration::from_secs(90) {
                return;
            }
            let (delay, stats) = match (ip, *kind) {
                (None, _) | (_, ProbeKind::NoPort) => (Delay::Failed, PingStats::default()),
                (Some(addr), _)
                    if bypass_tun
                        && !addr.is_loopback()
                        && (bypass.is_none() || addr.is_ipv6()) =>
                {
                    (Delay::NoRoute, PingStats::default())
                }
                (Some(addr), ProbeKind::Tcp(port)) => measure_tcp(addr, port, bypass, &cancelled),
                (Some(addr), ProbeKind::Hysteria2(port)) => {
                    // Servers that drop ICMP go straight to QUIC, which has its own retry.
                    let retry = port.is_none();
                    let icmp =
                        *icmp_once.get_or_init(|| measure_icmp(addr, bypass, retry, &cancelled));
                    if let Some((ms, st)) = icmp {
                        (Delay::Ms(ms), st)
                    } else if let Some(p) = port {
                        if let Some((ms, st)) = measure_quic(addr, p, bypass, &cancelled) {
                            (Delay::Quic(ms), st)
                        } else {
                            (
                                Delay::Failed,
                                PingStats {
                                    sent: 2,
                                    lost: 2,
                                    ..Default::default()
                                },
                            )
                        }
                    } else {
                        (
                            Delay::Failed,
                            PingStats {
                                sent: 2,
                                lost: 2,
                                ..Default::default()
                            },
                        )
                    }
                }
                (Some(addr), ProbeKind::Icmp) => {
                    let icmp =
                        *icmp_once.get_or_init(|| measure_icmp(addr, bypass, true, &cancelled));
                    match icmp {
                        Some((ms, st)) => (Delay::Ms(ms), st),
                        None => (
                            Delay::Failed,
                            PingStats {
                                sent: 2,
                                lost: 2,
                                ..Default::default()
                            },
                        ),
                    }
                }
            };
            if !cancelled.load(Ordering::Relaxed) {
                let _ = tx.send(Some(Reply {
                    ip,
                    delay,
                    stats,
                    ids: ids.clone(),
                }));
            }
        };

        for (wave_idx, chunk) in jobs.chunks(limit).enumerate() {
            if cancelled.load(Ordering::Relaxed) || start.elapsed() >= Duration::from_secs(90) {
                break;
            }
            if let Some((first, rest)) = chunk.split_first() {
                thread::scope(|s| {
                    for item in rest {
                        s.spawn(|| run_job(item));
                    }
                    run_job(first);
                });
            }
            if wave_idx + 1 < total_waves && !cancelled.load(Ordering::Relaxed) {
                pause_wave(&cancelled);
            }
        }
        let _ = tx.send(None);
    });
    Batch {
        inbox,
        waves,
        cancel,
    }
}

pub(super) enum Source {
    Direct(Batch),
    Proxy {
        batch: checks::Batch,
        aliases: Vec<Vec<usize>>,
    },
}
pub(super) struct Job {
    pub source: Source,
    pub scope: Vec<usize>,
    pub pos_by_row: Vec<usize>,
    pub before: Vec<(Delay, PingStats, Option<Instant>)>,
    pub answered: Vec<bool>,
    pub waves: Vec<Vec<usize>>,
    pub wave_cursor: usize,
    pub processed: usize,

    pub label: String,
    pub started_paint: bool,
}
impl Job {
    pub fn drain(&self) -> (Vec<Reply>, bool, Option<&'static str>) {
        let mut replies = Vec::new();
        let mut done = false;
        let mut error = None;
        match &self.source {
            Source::Direct(b) => {
                for reply in b.inbox.drain() {
                    if let Some(reply) = reply {
                        replies.push(reply)
                    } else {
                        done = true
                    }
                }
            }
            Source::Proxy { batch, aliases } => {
                for msg in batch.inbox.drain() {
                    match msg {
                        checks::Notice::Ping { row, sample } => replies.push(Reply {
                            ids: aliases[row].clone(),
                            ip: None,
                            delay: Delay::Via(sample),
                            stats: Default::default(),
                        }),
                        checks::Notice::Finished => done = true,
                        checks::Notice::Error(e) => {
                            error = Some(e);
                            done = true
                        }
                        checks::Notice::Result { .. } | checks::Notice::Speed { .. } => (),
                    }
                }
            }
        }
        (replies, done, error)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{TcpListener, UdpSocket};

    #[test]
    fn quic_vn_probe_and_reply_validation() {
        let cid = [0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88];
        let pkt = build_quic_vn_probe(&cid);
        assert_eq!(pkt.len(), 1200);
        assert_eq!(pkt[0] & 0x80, 0x80);
        assert_eq!(&pkt[6..14], &cid);

        // RFC 9000 §6 server VN response: Long Header, Version=0, DCID_len=0, SCID_len=8, SCID=cid
        let mut vn = vec![0x80, 0, 0, 0, 0, 0, 8];
        vn.extend_from_slice(&cid);
        vn.extend_from_slice(&[0, 0, 0, 1]); // Supported version QUIC v1
        assert!(is_quic_vn_reply(&vn, &cid));

        // Wrong CID must be rejected
        let mut wrong = vn.clone();
        wrong[7] ^= 0xff;
        assert!(!is_quic_vn_reply(&wrong, &cid));

        // Non-zero version must be rejected
        let mut non_vn = vn;
        non_vn[4] = 1;
        assert!(!is_quic_vn_reply(&non_vn, &cid));
    }

    #[test]
    fn lost_first_echo_is_retried() {
        let run = |replies: &[Option<u32>], retry, cancelled| {
            let mut calls = Vec::new();
            let result = sample_echo(
                |timeout| {
                    calls.push(timeout);
                    replies.get(calls.len() - 1).copied().flatten()
                },
                450,
                retry,
                &AtomicBool::new(cancelled),
            );
            (result.map(|(ms, st)| (ms, st.sent, st.lost)), calls)
        };
        let far = [None, Some(600), Some(610), Some(605)];
        assert_eq!(
            run(&far, true, false),
            (Some((605, 4, 1)), vec![450, 650, 650, 650])
        );
        assert_eq!(run(&far, false, false), (None, vec![450]));
        assert_eq!(run(&far, true, true), (None, vec![450]));
        assert_eq!(run(&[], true, false), (None, vec![450, 650]));
        assert_eq!(
            run(&[Some(20), Some(22), Some(21)], true, false),
            (Some((21, 3, 0)), vec![450, 220, 220])
        );
    }

    #[test]
    fn multi_sample_tcp_and_quic_loopback() {
        let cancel = AtomicBool::new(false);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let open_port = listener.local_addr().unwrap().port();
        let accept_thread = thread::spawn(move || {
            for s in listener.incoming().take(3).flatten() {
                drop(s);
            }
        });
        let (delay, stats) = measure_tcp(IpAddr::V4(Ipv4Addr::LOCALHOST), open_port, None, &cancel);
        accept_thread.join().unwrap();
        assert!(matches!(delay, Delay::Tcp(_)));
        assert_eq!(stats.sent, 3);
        assert_eq!(stats.lost, 0);

        // Closed port on loopback returns Refused promptly
        let tmp = TcpListener::bind("127.0.0.1:0").unwrap();
        let closed_port = tmp.local_addr().unwrap().port();
        drop(tmp);
        let (closed_delay, _) =
            measure_tcp(IpAddr::V4(Ipv4Addr::LOCALHOST), closed_port, None, &cancel);
        assert_eq!(closed_delay, Delay::Refused);

        // Mock QUIC VN responder on UDP loopback
        let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
        let uport = udp.local_addr().unwrap().port();
        let quic_srv = thread::spawn(move || {
            let mut buf = [0u8; 1500];
            for _ in 0..3 {
                let (n, peer) = udp.recv_from(&mut buf).unwrap();
                assert!(n >= 15);
                let mut reply = vec![0x80, 0, 0, 0, 0, 0, 8];
                reply.extend_from_slice(&buf[6..14]);
                reply.extend_from_slice(&[0, 0, 0, 1]);
                udp.send_to(&reply, peer).unwrap();
            }
        });
        let (qms, qstats) =
            measure_quic(IpAddr::V4(Ipv4Addr::LOCALHOST), uport, None, &cancel).unwrap();
        quic_srv.join().unwrap();
        assert!(qms < 250);
        assert_eq!(qstats.sent, 3);
        assert_eq!(qstats.lost, 0);
    }

    #[test]
    fn direct_ping_executes_in_ordered_batches() {
        let mut ports = Vec::new();
        let mut guards = Vec::new();
        for _ in 0..5 {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            ports.push(l.local_addr().unwrap().port());
            guards.push(thread::spawn(move || {
                for s in l.incoming().take(3).flatten() {
                    drop(s);
                }
            }));
        }
        let raw = ports
            .iter()
            .enumerate()
            .map(|(i, p)| format!("socks5://127.0.0.1:{p}#S{i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let list = profile::parse(&raw).unwrap();
        let opts = Options {
            method: Method::Tcp,
            workers: 2,
            ..Options::default()
        };
        let scope = [4usize, 1, 3, 0, 2];
        let started = Instant::now();
        let batch = begin(
            &list.items,
            &scope,
            &opts,
            false,
            crate::mail::Wake::default(),
        );
        assert_eq!(batch.waves, vec![vec![4, 1], vec![3, 0], vec![2]]);
        let mut order = Vec::new();
        while let Ok(Some(reply)) = batch.inbox.rx.recv() {
            assert!(matches!(reply.delay, Delay::Tcp(_)));
            order.extend(reply.ids);
        }
        // Two 45ms inter-batch pauses confirm strict sequential batch pacing across 3 waves.
        assert!(started.elapsed() >= Duration::from_millis(75));
        assert_eq!(order.len(), 5);
        // Wave 1 ({4,1}) completes before Wave 2 ({3,0}), which completes before Wave 3 ({2}).
        let mut w1 = order[0..2].to_vec();
        let mut w2 = order[2..4].to_vec();
        w1.sort_unstable();
        w2.sort_unstable();
        assert_eq!(w1, vec![1, 4]);
        assert_eq!(w2, vec![0, 3]);
        assert_eq!(order[4], 2);
        for g in guards {
            g.join().unwrap();
        }
    }
}
