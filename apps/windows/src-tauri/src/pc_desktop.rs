//! Coordinates discovery and outbound PC sessions. Bearer credentials stay in PcClient.
use crate::{
    network,
    pc_discovery::{DiscoveredPc, PcDiscovery},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use file_transfer_core::{
    FolderSelection, SessionInfo,
    model::{Descriptor, new_id, valid_device_name, valid_id},
    pc_client::{PcClient, PcProgress},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fmt::Write,
    net::Ipv4Addr,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::runtime::Handle;
use tokio_util::sync::CancellationToken;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExpectedPc {
    server_device_id: String,
    host: String,
    port: u16,
}
impl ExpectedPc {
    fn matches(&self, value: &Descriptor) -> bool {
        self.server_device_id == value.server_device_id
            && self.host == value.host
            && self.port == value.port
    }
}
#[derive(Default, Serialize)]
pub struct PcSnapshot {
    discovery_available: bool,
    discovered: Vec<DiscoveredPc>,
    linked: Vec<DiscoveredPc>,
    linking: bool,
    transfer: Option<PcTransfer>,
}
#[derive(Clone, Serialize)]
pub struct PcTransfer {
    pub id: String,
    peer_id: String,
    peer_name: String,
    pub active: bool,
    error: Option<String>,
    #[serde(flatten)]
    pub progress: PcProgress,
}

struct Link {
    endpoint: DiscoveredPc,
    client: Arc<PcClient>,
    lifetime: CancellationToken,
}
struct Outbound {
    view: PcTransfer,
    cancellation: CancellationToken,
}
struct Session {
    info: SessionInfo,
    name: String,
    client_id: String,
    runtime: Handle,
    discovery: Option<PcDiscovery>,
    discovery_available: bool,
    pairing: Option<CancellationToken>,
    links: BTreeMap<String, Link>,
    transfer: Option<Outbound>,
}
impl Session {
    fn remove_link(&mut self, peer: &str, notify: bool) {
        if let Some(transfer) = &self.transfer
            && transfer.view.active
            && transfer.view.peer_id == peer
        {
            transfer.cancellation.cancel();
        }
        if let Some(link) = self.links.remove(peer) {
            link.lifetime.cancel();
            if notify {
                self.runtime.spawn(async move {
                    let _ = link.client.disconnect().await;
                });
            }
        }
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        if let Some(pairing) = &self.pairing {
            pairing.cancel();
        }
        if let Some(transfer) = &self.transfer {
            transfer.cancellation.cancel();
        }
        for (_, link) in std::mem::take(&mut self.links) {
            link.lifetime.cancel();
            self.runtime.spawn(async move {
                let _ = link.client.disconnect().await;
            });
        }
    }
}

#[derive(Clone, Default)]
pub struct PcDesktop(Arc<Mutex<Option<Session>>>);

impl PcDesktop {
    pub fn start(&self, info: SessionInfo, name: String, runtime: Handle) {
        let discovery = PcDiscovery::open(&info, &name).ok();
        let discovery_available = discovery.is_some();
        self.0.lock().unwrap().replace(Session {
            info,
            name,
            discovery,
            discovery_available,
            runtime,
            client_id: new_id(),
            pairing: None,
            links: BTreeMap::new(),
            transfer: None,
        });
    }
    pub fn stop(&self) {
        self.0.lock().unwrap().take();
    }

    pub fn advertise(&self, enabled: bool) {
        if let Some(session) = self.0.lock().unwrap().as_mut()
            && let Some(discovery) = &mut session.discovery
        {
            session.discovery_available = discovery.set_advertising(enabled).is_ok();
        }
    }

    pub fn snapshot(&self, session_id: Option<&str>) -> PcSnapshot {
        let mut state = self.0.lock().unwrap();
        let Some(session) = state
            .as_mut()
            .filter(|s| Some(s.info.session_id.as_str()) == session_id)
        else {
            return PcSnapshot::default();
        };
        PcSnapshot {
            discovery_available: session.discovery_available,
            discovered: session
                .discovery
                .as_mut()
                .map_or_else(Vec::new, PcDiscovery::peers),
            linked: session
                .links
                .values()
                .map(|link| link.endpoint.clone())
                .collect(),
            linking: session.pairing.is_some(),
            transfer: session
                .transfer
                .as_ref()
                .map(|transfer| transfer.view.clone()),
        }
    }

    pub fn transfer(&self) -> Option<PcTransfer> {
        self.0
            .lock()
            .unwrap()
            .as_ref()?
            .transfer
            .as_ref()
            .map(|transfer| transfer.view.clone())
    }

    pub async fn pair(
        &self,
        session_id: &str,
        code: &str,
        expected: Option<ExpectedPc>,
    ) -> Result<DiscoveredPc, String> {
        let descriptor = decode_code(code)?;
        if expected.is_some_and(|hint| !hint.matches(&descriptor)) {
            return Err("pc_mismatch".into());
        }
        let mut endpoint = DiscoveredPc {
            server_device_id: descriptor.server_device_id.clone(),
            port: descriptor.port,
            host: descriptor.host.clone(),
            name: String::new(),
        };
        let (client_id, name, cancel) = {
            let mut state = self.0.lock().unwrap();
            let session = current(&mut state, session_id)?;
            if session.info.server_device_id == descriptor.server_device_id {
                return Err("pc_self".into());
            }
            if !network::on_link(
                session.info.host.parse().unwrap(),
                descriptor.host.parse().unwrap(),
            ) {
                return Err("pc_outside_network".into());
            }
            if let Some(link) = session.links.get(&endpoint.server_device_id) {
                return Err(if link.endpoint.host == endpoint.host
                    && link.endpoint.port == endpoint.port
                {
                    "already_paired"
                } else {
                    "pc_link_changed"
                }
                .into());
            }
            if session.pairing.is_some() || session.links.len() >= 16 {
                return Err("busy".into());
            }
            let cancel = CancellationToken::new();
            session.pairing = Some(cancel.clone());
            (session.client_id.clone(), session.name.clone(), cancel)
        };
        let result = PcClient::pair(descriptor, &client_id, &name, cancel).await;
        let mut state = self.0.lock().unwrap();
        let session = match current(&mut state, session_id) {
            Ok(session) => session,
            Err(error) => {
                if let Ok(client) = result {
                    tokio::spawn(async move {
                        let _ = client.disconnect().await;
                    });
                }
                return Err(error);
            }
        };
        session.pairing = None;
        let client = Arc::new(result.map_err(|fault| fault.code.to_owned())?);
        endpoint.name = client.server_name().to_owned();
        let lifetime = CancellationToken::new();
        session.links.insert(
            endpoint.server_device_id.clone(),
            Link {
                endpoint: endpoint.clone(),
                client: client.clone(),
                lifetime: lifetime.clone(),
            },
        );
        session.runtime.spawn(Self::keep_alive(
            self.clone(),
            session_id.to_owned(),
            endpoint.server_device_id.clone(),
            client,
            lifetime,
        ));
        Ok(endpoint)
    }

    async fn keep_alive(
        self,
        session_id: String,
        peer: String,
        client: Arc<PcClient>,
        lifetime: CancellationToken,
    ) {
        let mut consecutive_failures = 0;
        loop {
            tokio::select! {
                _ = lifetime.cancelled() => return,
                _ = tokio::time::sleep(Duration::from_secs(8)) => {}
            }
            let result = tokio::select! {
                _ = lifetime.cancelled() => return,
                result = client.heartbeat() => result,
            };
            match result {
                Ok(()) => consecutive_failures = 0,
                Err(error) => {
                    consecutive_failures += 1;
                    if error.status == 401 || consecutive_failures >= 2 {
                        let mut state = self.0.lock().unwrap();
                        if let Ok(session) = current(&mut state, &session_id)
                            && session
                                .links
                                .get(&peer)
                                .is_some_and(|link| Arc::ptr_eq(&client, &link.client))
                        {
                            session.remove_link(&peer, false);
                        }
                        return;
                    }
                }
            }
        }
    }

    pub fn disconnect(&self, session_id: &str, peer: &str) -> Result<(), String> {
        let mut state = self.0.lock().unwrap();
        let session = current(&mut state, session_id)?;
        if !session.links.contains_key(peer) {
            return Err("pc_not_linked".into());
        }
        session.remove_link(peer, true);
        Ok(())
    }

    pub fn send(
        &self,
        session_id: &str,
        peer_id: &str,
        selection: FolderSelection,
    ) -> Result<String, String> {
        let mut state = self.0.lock().unwrap();
        let session = current(&mut state, session_id)?;
        if session
            .transfer
            .as_ref()
            .is_some_and(|transfer| transfer.view.active)
        {
            return Err("busy".into());
        }
        let link = session.links.get(peer_id).ok_or("pc_not_linked")?;
        let client = link.client.clone();
        let peer_name = link.endpoint.name.clone();
        let id = new_id();
        let cancellation = CancellationToken::new();
        session.transfer = Some(Outbound {
            view: PcTransfer {
                id: id.clone(),
                peer_id: peer_id.into(),
                peer_name,
                active: true,
                error: None,
                progress: PcProgress {
                    state: "preparing".into(),
                    file_name: None,
                    bytes_transferred: "0".into(),
                    size_bytes: "0".into(),
                    index: 0,
                    total: selection.sources.len(),
                    verified_files: 0,
                },
            },
            cancellation: cancellation.clone(),
        });
        let operation_id = id.clone();
        let session_id = session_id.to_owned();
        let desktop = self.clone();
        session.runtime.spawn(async move {
            let progress_desktop = desktop.clone();
            let progress_id = operation_id.clone();
            let progress_session = session_id.clone();
            let result = client
                .send(selection, cancellation, move |progress| {
                    progress_desktop.update(&progress_session, &progress_id, |view| {
                        view.progress = progress
                    });
                })
                .await;
            desktop.update(&session_id, &operation_id, |view| {
                view.active = false;
                match result {
                    Ok(()) => view.progress.state = "completed".into(),
                    Err(error) => {
                        view.progress.state = if error.code == "cancelled" {
                            "cancelled"
                        } else {
                            "failed"
                        }
                        .into();
                        view.error = Some(error.code.to_owned());
                    }
                }
            });
        });
        Ok(id)
    }

    fn update(&self, session_id: &str, operation: &str, update: impl FnOnce(&mut PcTransfer)) {
        let mut state = self.0.lock().unwrap();
        if let Ok(session) = current(&mut state, session_id)
            && let Some(transfer) = &mut session.transfer
            && transfer.view.id == operation
            && transfer.view.active
        {
            update(&mut transfer.view);
        }
    }

    pub fn cancel(&self, session_id: &str, operation: &str) -> Result<(), String> {
        let mut state = self.0.lock().unwrap();
        let session = current(&mut state, session_id)?;
        let transfer = session
            .transfer
            .as_ref()
            .filter(|transfer| transfer.view.id == operation && transfer.view.active)
            .ok_or("invalid_state")?;
        transfer.cancellation.cancel();
        Ok(())
    }
}

fn current<'a>(state: &'a mut Option<Session>, id: &str) -> Result<&'a mut Session, String> {
    state
        .as_mut()
        .filter(|session| session.info.session_id == id)
        .ok_or_else(|| "session_closed".into())
}

pub fn machine_name() -> String {
    std::env::var("COMPUTERNAME")
        .ok()
        .filter(|name| valid_device_name(name))
        .unwrap_or_else(|| "PC personal".into())
}

fn hex(bytes: &[u8]) -> String {
    let mut result = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(result, "{byte:02x}").unwrap();
    }
    result
}

fn decode_code(code: &str) -> Result<Descriptor, String> {
    let invalid = || "invalid_pc_code".to_owned();
    let encoded = code
        .trim()
        .strip_prefix("FT1-")
        .filter(|s| s.len() == 115)
        .ok_or_else(invalid)?;
    let bytes = URL_SAFE_NO_PAD.decode(encoded).map_err(|_| invalid())?;
    if bytes.len() != 86 || URL_SAFE_NO_PAD.encode(&bytes) != encoded {
        return Err(invalid());
    }
    let host = Ipv4Addr::new(bytes[0], bytes[1], bytes[2], bytes[3]);
    let port = u16::from_be_bytes([bytes[4], bytes[5]]);
    let id = hex(&bytes[6..22]);
    let server_device_id = format!(
        "{}-{}-{}-{}-{}",
        &id[..8],
        &id[8..12],
        &id[12..16],
        &id[16..20],
        &id[20..]
    );
    if !network::usable(host) || port < 1024 || !valid_id(&server_device_id) {
        return Err(invalid());
    }
    Ok(Descriptor {
        v: 1,
        host: host.to_string(),
        port,
        server_device_id,
        cert_sha256: hex(&bytes[22..54]),
        pairing_token: URL_SAFE_NO_PAD.encode(&bytes[54..]),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ft1_matches_receiver_and_rejects_non_canonical_codes() {
        let mut bytes = [0; 86];
        bytes[..8].copy_from_slice(&[192, 168, 1, 42, 200, 137, 0x11, 0x11]);
        bytes[12] = 0x40;
        bytes[14] = 0x80;
        bytes[22..54].fill(0xaa);
        let code = format!("FT1-{}", URL_SAFE_NO_PAD.encode(bytes));
        let descriptor = decode_code(&format!(" {code}\n")).unwrap();
        assert_eq!(descriptor.host, "192.168.1.42");
        assert_eq!(descriptor.port, 51337);
        assert_eq!(descriptor.cert_sha256, "aa".repeat(32));
        let mut hint = ExpectedPc {
            server_device_id: descriptor.server_device_id.clone(),
            host: descriptor.host.clone(),
            port: descriptor.port,
        };
        assert!(hint.matches(&descriptor));
        hint.port += 1;
        assert!(!hint.matches(&descriptor));
        assert!(decode_code(&format!("{code}=")).is_err());
        assert!(decode_code(&format!("{}B", &code[..code.len() - 1])).is_err());
        bytes[12] = 0x20;
        assert!(decode_code(&format!("FT1-{}", URL_SAFE_NO_PAD.encode(bytes))).is_err());
    }
}
