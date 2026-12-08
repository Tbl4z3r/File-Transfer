//! Unauthenticated DNS-SD hints. A peer must still be checked against a trusted FT1 code.
//! Own this object for exactly one visible session, under the UI state's mutex; `peers`
//! drains events without waiting for network traffic. Dropping it stops all mDNS work.
use file_transfer_core::{
    SessionInfo,
    model::{valid_device_name, valid_id},
};
use mdns_sd::{IfKind, Receiver, ResolvedService, ServiceDaemon, ServiceEvent, ServiceInfo};
use serde::Serialize;
use std::{
    collections::{BTreeMap, HashSet},
    net::{IpAddr, Ipv4Addr},
};

const SERVICE_TYPE: &str = "_filetransfer._tcp.local.";
const TTL_SECONDS: u32 = 30;
const MAX_PEERS: usize = 128;
// The library's subscription is bounded at 1,000 events. Bound work even during a flood.
const MAX_EVENTS: usize = 1024;

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct DiscoveredPc {
    pub server_device_id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
}

pub struct PcDiscovery {
    backend: Box<dyn Backend + Send>,
    service: ServiceInfo,
    own_id: String,
    advertising: bool,
    cache: BTreeMap<String, DiscoveredPc>,
}

impl PcDiscovery {
    /// Starts browsing, without advertising. Uses the listener's actual IPv4 and port.
    pub fn open(info: &SessionInfo, name: &str) -> Result<Self, String> {
        let service = local_service(info, name)?;
        let daemon = ServiceDaemon::new().map_err(|e| e.to_string())?;
        let setup = (|| {
            daemon.disable_interface(IfKind::All)?;
            daemon.enable_interface(IfKind::Addr(IpAddr::V4(info.host.parse().unwrap())))?;
            daemon.browse(SERVICE_TYPE)
        })();
        let events = match setup {
            Ok(events) => events,
            Err(error) => {
                stop_daemon(daemon);
                return Err(error.to_string());
            }
        };
        Ok(Self::with_backend(
            info,
            service,
            Box::new(MdnsBackend { daemon, events }),
        ))
    }

    fn with_backend(
        info: &SessionInfo,
        service: ServiceInfo,
        backend: Box<dyn Backend + Send>,
    ) -> Self {
        Self {
            backend,
            service,
            own_id: info.server_device_id.clone(),
            advertising: false,
            cache: BTreeMap::new(),
        }
    }

    /// Call when Receive changes. Success means the nonblocking command was queued.
    pub fn set_advertising(&mut self, enabled: bool) -> Result<(), String> {
        if enabled == self.advertising {
            return Ok(());
        }
        if enabled {
            self.backend.register(self.service.clone())?;
        } else {
            self.backend.unregister(self.service.get_fullname())?;
        }
        self.advertising = enabled;
        Ok(())
    }

    /// Snapshot after applying replacements, goodbyes and real DNS TTL expiry events.
    pub fn peers(&mut self) -> Vec<DiscoveredPc> {
        // Overflow disconnects the library subscription. Never retain hints after losing
        // removals: clear it and start a fresh browse (including the daemon's live cache).
        if self.backend.disconnected() {
            self.cache.clear();
            if self.backend.restart().is_err() {
                return Vec::new();
            }
        }
        for _ in 0..MAX_EVENTS {
            let Some(event) = self.backend.next() else {
                break;
            };
            self.apply(event);
        }
        let mut ids = HashSet::new();
        self.cache
            .values()
            .filter(|peer| ids.insert(peer.server_device_id.clone()))
            .cloned()
            .collect()
    }

    fn apply(&mut self, event: ServiceEvent) {
        match event {
            ServiceEvent::ServiceResolved(service) => {
                let key = service.get_fullname().to_ascii_lowercase();
                // An invalid replacement must also invalidate its previous usable hint.
                self.cache.remove(&key);
                if let Some(peer) = validate_peer(&service, &self.own_id)
                    && self.cache.len() < MAX_PEERS
                {
                    self.cache.insert(key, peer);
                }
            }
            ServiceEvent::ServiceRemoved(ty, fullname) if ty.eq_ignore_ascii_case(SERVICE_TYPE) => {
                self.cache.remove(&fullname.to_ascii_lowercase());
            }
            ServiceEvent::SearchStopped(ty) if ty.eq_ignore_ascii_case(SERVICE_TYPE) => {
                self.cache.clear()
            }
            _ => {}
        }
    }
}

impl Drop for PcDiscovery {
    fn drop(&mut self) {
        // Shutdown itself sends goodbyes for every registered service and stops browse.
        // No recv/join/sleep while the UI lock might be held.
        self.backend.shutdown();
    }
}

fn usable_ipv4(ip: Ipv4Addr) -> bool {
    !ip.is_unspecified() && !ip.is_multicast() && ip != Ipv4Addr::BROADCAST
}

fn local_service(info: &SessionInfo, name: &str) -> Result<ServiceInfo, String> {
    let ip = info
        .host
        .parse::<Ipv4Addr>()
        .map_err(|_| "IPv4 de sesión inválida")?;
    if !usable_ipv4(ip)
        || info.port < 1024
        || !valid_id(&info.server_device_id)
        || !valid_device_name(name)
    {
        return Err("Datos de anuncio inválidos".into());
    }
    // TXT strings have one-byte lengths, including "name=" (5 bytes).
    if name.len() > 250 {
        return Err("Nombre demasiado largo para DNS-SD".into());
    }
    let id = &info.server_device_id;
    let mut service = ServiceInfo::new(
        SERVICE_TYPE,
        id,
        &format!("ft-{id}.local."),
        IpAddr::V4(ip),
        info.port,
        [("id", id.as_str()), ("name", name), ("v", "1")].as_slice(),
    )
    .map_err(|e| e.to_string())?;
    service
        .set_host_ttl(TTL_SECONDS)
        .map_err(|e| e.to_string())?;
    service
        .set_other_ttl(TTL_SECONDS)
        .map_err(|e| e.to_string())?;
    service.set_interfaces(vec![IfKind::Addr(IpAddr::V4(ip))]);
    Ok(service)
}

fn txt<'a>(service: &'a ResolvedService, key: &str) -> Option<&'a str> {
    // Do not accept the library's lossy/empty fallback for invalid UTF-8 TXT data.
    std::str::from_utf8(service.get_property_val(key)??).ok()
}

fn validate_peer(service: &ResolvedService, own_id: &str) -> Option<DiscoveredPc> {
    if !service.ty_domain.eq_ignore_ascii_case(SERVICE_TYPE) || service.port < 1024 {
        return None;
    }
    let id = txt(service, "id")?;
    let name = txt(service, "name")?;
    if txt(service, "v")? != "1"
        || !valid_id(id)
        || id == own_id
        || !valid_device_name(name)
        || name.len() > 250
    {
        return None;
    }
    // Stable choice when several A records are present; never use an advertised DNS
    // hostname/URL, IPv6, unspecified or multicast address as the connection target.
    let host = service
        .get_addresses_v4()
        .into_iter()
        .filter(|ip| usable_ipv4(*ip))
        .min()?;
    Some(DiscoveredPc {
        server_device_id: id.into(),
        name: name.into(),
        host: host.to_string(),
        port: service.port,
    })
}

trait Backend {
    fn register(&mut self, service: ServiceInfo) -> Result<(), String>;
    fn unregister(&mut self, fullname: &str) -> Result<(), String>;
    fn next(&mut self) -> Option<ServiceEvent>;
    fn disconnected(&self) -> bool;
    fn restart(&mut self) -> Result<(), String>;
    fn shutdown(&mut self);
}
struct MdnsBackend {
    daemon: ServiceDaemon,
    events: Receiver<ServiceEvent>,
}
impl Backend for MdnsBackend {
    fn register(&mut self, service: ServiceInfo) -> Result<(), String> {
        self.daemon.register(service).map_err(|e| e.to_string())
    }
    fn unregister(&mut self, fullname: &str) -> Result<(), String> {
        self.daemon
            .unregister(fullname)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
    fn next(&mut self) -> Option<ServiceEvent> {
        self.events.try_recv().ok()
    }
    fn disconnected(&self) -> bool {
        self.events.is_disconnected()
    }
    fn restart(&mut self) -> Result<(), String> {
        self.events = self
            .daemon
            .browse(SERVICE_TYPE)
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    fn shutdown(&mut self) {
        stop_daemon(self.daemon.clone());
    }
}
fn stop_daemon(daemon: ServiceDaemon) {
    if daemon.shutdown().is_err() {
        // A saturated command queue must not leak the worker or block the UI.
        // Retrying is exceptional and runs away from the UI state lock.
        let _ = std::thread::Builder::new()
            .name("mdns-close".into())
            .spawn(move || {
                loop {
                    match daemon.shutdown() {
                        Ok(_) | Err(mdns_sd::Error::DaemonShutdown) => break,
                        Err(_) => std::thread::sleep(std::time::Duration::from_millis(20)),
                    }
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        collections::VecDeque,
        sync::{Arc, Mutex},
    };
    const OWN: &str = "f63d4821-9411-443c-b367-ff29b6b9dc5f";
    const REMOTE: &str = "619148ee-5c03-4ab1-bd10-c75d1c5cdd5b";
    fn info(id: &str) -> SessionInfo {
        SessionInfo {
            session_id: OWN.into(),
            host: "192.168.1.10".into(),
            port: 49681,
            server_device_id: id.into(),
            cert_sha256: "private fingerprint must not be advertised".into(),
        }
    }
    fn resolved(id: &str) -> ResolvedService {
        local_service(&info(id), "PC salón")
            .unwrap()
            .as_resolved_service()
    }
    fn event(id: &str) -> ServiceEvent {
        ServiceEvent::ServiceResolved(Box::new(resolved(id)))
    }
    #[derive(Default)]
    struct State {
        events: VecDeque<ServiceEvent>,
        calls: Vec<String>,
        disconnected: bool,
        fail: bool,
    }
    struct Fake(Arc<Mutex<State>>);
    impl Backend for Fake {
        fn register(&mut self, service: ServiceInfo) -> Result<(), String> {
            let mut state = self.0.lock().unwrap();
            if state.fail {
                return Err("offline".into());
            }
            state
                .calls
                .push(format!("register:{}", service.get_fullname()));
            Ok(())
        }
        fn unregister(&mut self, _: &str) -> Result<(), String> {
            let mut state = self.0.lock().unwrap();
            if state.fail {
                return Err("offline".into());
            }
            state.calls.push("unregister".into());
            Ok(())
        }
        fn next(&mut self) -> Option<ServiceEvent> {
            self.0.lock().unwrap().events.pop_front()
        }
        fn disconnected(&self) -> bool {
            self.0.lock().unwrap().disconnected
        }
        fn restart(&mut self) -> Result<(), String> {
            let mut state = self.0.lock().unwrap();
            state.calls.push("browse".into());
            state.disconnected = false;
            state.events.clear();
            Ok(())
        }
        fn shutdown(&mut self) {
            self.0
                .lock()
                .unwrap()
                .calls
                .push("shutdown-with-goodbyes".into());
        }
    }
    fn offline() -> (PcDiscovery, Arc<Mutex<State>>) {
        let state = Arc::new(Mutex::new(State::default()));
        let info = info(OWN);
        (
            PcDiscovery::with_backend(
                &info,
                local_service(&info, "Mi PC").unwrap(),
                Box::new(Fake(state.clone())),
            ),
            state,
        )
    }
    #[test]
    fn announcement_uses_real_endpoint_and_public_txt_only() {
        let service = local_service(&info(OWN), "Mi PC").unwrap();
        assert_eq!(service.get_property_val_str("id"), Some(OWN));
        assert_eq!(service.get_property_val_str("name"), Some("Mi PC"));
        assert_eq!(service.get_property_val_str("v"), Some("1"));
        let resolved = service.as_resolved_service();
        assert_eq!(resolved.get_properties().len(), 3);
        assert_eq!(resolved.port, 49681);
        assert_eq!(
            resolved.get_addresses_v4(),
            HashSet::from(["192.168.1.10".parse().unwrap()])
        );
        assert!(validate_peer(&resolved, OWN).is_none());
    }
    #[test]
    fn rejects_invalid_local_data_before_opening_sockets() {
        for host in [
            "example.com",
            "::1",
            "0.0.0.0",
            "224.0.0.251",
            "255.255.255.255",
        ] {
            let mut info = info(OWN);
            info.host = host.into();
            assert!(local_service(&info, "PC").is_err());
        }
        let mut info = info(OWN);
        info.port = 0;
        assert!(local_service(&info, "PC").is_err());
        for name in ["", "bad\nname", &"a".repeat(65), &"😀".repeat(64)] {
            assert!(local_service(&self::info(OWN), name).is_err());
        }
        assert!(local_service(&self::info("not-a-uuid"), "PC").is_err());
    }
    #[test]
    fn validates_untrusted_txt_version_uuid_name_address_and_port() {
        let valid = resolved(REMOTE);
        assert_eq!(validate_peer(&valid, OWN).unwrap().server_device_id, REMOTE);
        for props in [
            vec![("id", "bad"), ("name", "PC"), ("v", "1")],
            vec![("id", REMOTE), ("name", "bad\nname"), ("v", "1")],
            vec![("id", REMOTE), ("name", "PC"), ("v", "2")],
            vec![("id", REMOTE), ("v", "1")],
        ] {
            let service = ServiceInfo::new(
                SERVICE_TYPE,
                REMOTE,
                "remote.local.",
                "192.168.1.11",
                49681,
                props.as_slice(),
            )
            .unwrap()
            .as_resolved_service();
            assert!(validate_peer(&service, OWN).is_none());
        }
        let mut invalid = valid.clone();
        invalid.port = 80;
        assert!(validate_peer(&invalid, OWN).is_none());
        invalid = valid.clone();
        invalid.addresses.clear();
        assert!(validate_peer(&invalid, OWN).is_none());
        invalid = valid.clone();
        invalid.ty_domain = "_other._tcp.local.".into();
        assert!(validate_peer(&invalid, OWN).is_none());
        // Non-UTF-8 bytes must not be interpreted as a display name.
        invalid = valid;
        use mdns_sd::IntoTxtProperties;
        invalid.txt_properties = [
            ("id", REMOTE.as_bytes()),
            ("name", &[0xff][..]),
            ("v", b"1"),
        ]
        .into_iter()
        .map(mdns_sd::TxtProperty::from)
        .collect::<Vec<_>>()
        .into_txt_properties();
        assert!(validate_peer(&invalid, OWN).is_none());
    }
    #[test]
    fn applies_replacement_goodbye_ttl_and_subscription_loss_offline() {
        let (mut discovery, state) = offline();
        state
            .lock()
            .unwrap()
            .events
            .extend([event(OWN), event(REMOTE)]);
        assert_eq!(discovery.peers().len(), 1);
        let mut replacement = resolved(REMOTE);
        replacement.port = 49999;
        state
            .lock()
            .unwrap()
            .events
            .push_back(ServiceEvent::ServiceResolved(Box::new(replacement.clone())));
        assert_eq!(discovery.peers()[0].port, 49999);
        replacement.port = 0;
        state
            .lock()
            .unwrap()
            .events
            .push_back(ServiceEvent::ServiceResolved(Box::new(replacement)));
        assert!(discovery.peers().is_empty());
        for _ in 0..2 {
            state.lock().unwrap().events.push_back(event(REMOTE));
            assert_eq!(discovery.peers().len(), 1);
            // mdns-sd emits this same event for goodbyes and expired records.
            state
                .lock()
                .unwrap()
                .events
                .push_back(ServiceEvent::ServiceRemoved(
                    SERVICE_TYPE.into(),
                    resolved(REMOTE).fullname.to_uppercase(),
                ));
            assert!(discovery.peers().is_empty());
        }
        state.lock().unwrap().events.push_back(event(REMOTE));
        assert_eq!(discovery.peers().len(), 1);
        state.lock().unwrap().disconnected = true;
        assert!(discovery.peers().is_empty());
        assert_eq!(state.lock().unwrap().calls, ["browse"]);
    }
    #[test]
    fn bounds_cache_and_deduplicates_device_ids() {
        let (mut discovery, _) = offline();
        for i in 0..MAX_PEERS + 20 {
            let mut service = resolved(REMOTE);
            service.fullname = format!("{i}.{SERVICE_TYPE}");
            discovery.apply(ServiceEvent::ServiceResolved(Box::new(service)));
        }
        assert_eq!(discovery.cache.len(), MAX_PEERS);
        assert_eq!(discovery.peers().len(), 1);
    }
    #[test]
    fn advertising_toggle_error_retry_and_drop_are_offline_and_idempotent() {
        let (mut discovery, state) = offline();
        assert!(state.lock().unwrap().calls.is_empty());
        discovery.set_advertising(false).unwrap();
        state.lock().unwrap().fail = true;
        assert!(discovery.set_advertising(true).is_err());
        state.lock().unwrap().fail = false;
        discovery.set_advertising(true).unwrap();
        discovery.set_advertising(true).unwrap();
        state.lock().unwrap().fail = true;
        assert!(discovery.set_advertising(false).is_err());
        state.lock().unwrap().fail = false;
        discovery.set_advertising(false).unwrap();
        discovery.set_advertising(false).unwrap();
        drop(discovery);
        let state = state.lock().unwrap();
        assert_eq!(state.calls.len(), 3);
        assert!(state.calls[0].starts_with("register:"));
        assert_eq!(&state.calls[1..], &["unregister", "shutdown-with-goodbyes"]);
    }
    #[test]
    #[ignore = "requires FT_MDNS_SMOKE_IPV4 and multicast on that local interface"]
    fn real_mdns_browse_announce_withdraw_and_drop() {
        use std::time::{Duration, Instant};
        let host = std::env::var("FT_MDNS_SMOKE_IPV4").expect("set local interface IPv4");
        let mut observer_info = info(OWN);
        observer_info.host = host.clone();
        let mut receiver_info = info(REMOTE);
        receiver_info.host = host;
        let mut observer = PcDiscovery::open(&observer_info, "Observer").unwrap();
        let mut receiver = PcDiscovery::open(&receiver_info, "Receiver").unwrap();
        let wait_for = |observer: &mut PcDiscovery, present: bool| {
            let deadline = Instant::now() + Duration::from_secs(12);
            loop {
                let peers = observer.peers();
                let found = peers.iter().find(|p| p.server_device_id == REMOTE);
                if found.is_some() == present {
                    if let Some(peer) = found {
                        assert_eq!(peer.host, receiver_info.host);
                        assert_eq!(peer.port, receiver_info.port);
                        assert_eq!(peer.name, "Receiver");
                    }
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "multicast state did not become {present}"
                );
                std::thread::sleep(Duration::from_millis(25));
            }
        };
        assert!(observer.peers().is_empty());
        receiver.set_advertising(true).unwrap();
        wait_for(&mut observer, true);
        assert!(receiver.peers().is_empty(), "must ignore own announcement");
        receiver.set_advertising(false).unwrap();
        wait_for(&mut observer, false);
        receiver.set_advertising(true).unwrap();
        wait_for(&mut observer, true);
        drop(receiver);
        wait_for(&mut observer, false);
    }
    #[test]
    #[ignore = "requires FT_MDNS_SMOKE_IPV4 and multicast; waits for actual 30s DNS TTL"]
    fn real_mdns_abrupt_exit_expires() {
        use std::time::{Duration, Instant};
        let host = std::env::var("FT_MDNS_SMOKE_IPV4").expect("set local interface IPv4");
        if std::env::var_os("FT_MDNS_TTL_CHILD").is_some() {
            let mut info = info(REMOTE);
            info.host = host;
            let mut receiver = PcDiscovery::open(&info, "TTL Receiver").unwrap();
            receiver.set_advertising(true).unwrap();
            std::thread::sleep(Duration::from_secs(90));
            return;
        }
        let mut info = info(OWN);
        info.host = host;
        let mut observer = PcDiscovery::open(&info, "TTL Observer").unwrap();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "pc_discovery::tests::real_mdns_abrupt_exit_expires",
                "--ignored",
            ])
            .env("FT_MDNS_TTL_CHILD", "1")
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(12);
        let found = loop {
            if observer
                .peers()
                .iter()
                .any(|peer| peer.server_device_id == REMOTE)
            {
                break true;
            }
            if Instant::now() >= deadline {
                break false;
            }
            std::thread::sleep(Duration::from_millis(25));
        };
        // Terminate without Rust Drop or DNS goodbyes to exercise the daemon's TTL expiry.
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(found, "advertiser subprocess was not discovered");
        let killed_at = Instant::now();
        while observer
            .peers()
            .iter()
            .any(|peer| peer.server_device_id == REMOTE)
        {
            assert!(
                killed_at.elapsed() < Duration::from_secs(40),
                "TTL failed to invalidate peer"
            );
            std::thread::sleep(Duration::from_millis(25));
        }
        eprintln!(
            "peer expired {:.2}s after abrupt termination",
            killed_at.elapsed().as_secs_f64()
        );
    }
}
