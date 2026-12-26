//! Announces this PC on the LAN with mDNS (PROTOCOL.md 6). It shares port 5353 with avahi-daemon.

use super::Interfaces;
use anyhow::Result;
use mdns_sd::{IfKind, ServiceDaemon, ServiceInfo};
use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;
use std::time::Duration;

const GOODBYE: Duration = Duration::from_millis(500);

pub(crate) struct Discovery {
    identity: ServiceIdentity,
    current: Option<(ServiceDaemon, Advertisement)>,
}

impl Discovery {
    pub(crate) fn new(name: &str, spki: [u8; 32]) -> Self {
        Self { identity: ServiceIdentity::new(name, spki), current: None }
    }

    /// Make the announcement match. `again` repeats it even if nothing changed, for example after a suspend.
    pub(crate) fn update(&mut self, interfaces: &Interfaces, port: u16, pair_open: bool, again: bool) -> Result<()> {
        let next = Advertisement { interfaces: interfaces.advertised.clone(), port, pair_open };
        if let Some((daemon, announced)) = &mut self.current {
            if *announced == next && !again {
                return Ok(());
            }
            if announced.interfaces == next.interfaces && !again {
                // The same call again replaces the record and announces it.
                daemon.register(self.identity.service(&next)?)?;
                *announced = next;
                return Ok(());
            }
        }
        // The library announces a service only on the interfaces it knew when it started. After a change of network
        // it needs a fresh start, or nobody would hear from this PC until the next restart.
        self.withdraw();
        if next.interfaces.is_empty() {
            return Ok(());
        }
        let daemon = quiet(ServiceDaemon::new()?)?;
        for name in next.interfaces.keys() {
            daemon.enable_interface(IfKind::Name(name.clone()))?;
        }
        daemon.register(self.identity.service(&next)?)?;
        self.current = Some((daemon, next));
        Ok(())
    }

    /// Say goodbye without waiting for it.
    fn withdraw(&mut self) -> Option<mdns_sd::Receiver<mdns_sd::DaemonStatus>> {
        let (daemon, _) = self.current.take()?;
        let _ = daemon.unregister(&self.identity.fullname());
        daemon.shutdown().ok()
    }

    /// Say goodbye and give it a moment to go out before the process ends.
    pub(crate) async fn close(mut self) {
        if let Some(done) = self.withdraw() {
            let _ = tokio::time::timeout(GOODBYE, done.recv_async()).await;
        }
    }
}

impl Drop for Discovery {
    fn drop(&mut self) {
        self.withdraw();
    }
}

/// Nothing that happens on its own: no interfaces yet, and no wakeups.
fn quiet(daemon: ServiceDaemon) -> Result<ServiceDaemon> {
    // It would look for new addresses every few seconds. `AddressWatch` does that without waking up. Not 0, which is
    // meant to switch it off: the first check is planned already, and with 0 it plans the next one for at once,
    // for ever, 850 times a second (mdns-sd 0.17.2).
    daemon.set_ip_check_interval(u32::MAX)?;
    daemon.disable_interface(IfKind::All)?;
    Ok(daemon)
}

#[derive(PartialEq, Eq)]
struct Advertisement {
    interfaces: BTreeMap<String, BTreeSet<IpAddr>>,
    port: u16,
    pair_open: bool,
}

struct ServiceIdentity {
    name: String,
    instance: String,
    host: String,
    short_id: String,
}

impl ServiceIdentity {
    fn new(name: &str, spki: [u8; 32]) -> Self {
        let short_id = lk_proto::pair::hex(&spki[..8]);
        // A TXT entry holds 255 bytes with its key.
        let name = &name[..name.floor_char_boundary(250)];
        // The library takes a dot for the end of the instance name, and then nobody finds a PC called "pc.home". Phones
        // show the name from the TXT entry. An instance name holds 63 bytes, with " (2)" when two PCs have the same one.
        let instance = name[..name.floor_char_boundary(56)].replace('.', "-");
        Self { name: name.to_owned(), instance, host: format!("linkable-{short_id}.local."), short_id }
    }

    fn fullname(&self) -> String {
        format!("{}.{}", self.instance, lk_proto::SERVICE_TYPE)
    }

    fn service(&self, advertisement: &Advertisement) -> Result<ServiceInfo> {
        let addresses: Vec<_> = advertisement.interfaces.values().flatten().copied().collect();
        let mut txt = vec![("v", "2"), ("id", self.short_id.as_str()), ("name", self.name.as_str())];
        if advertisement.pair_open {
            txt.push(("pair", "1"));
        }
        let mut service = ServiceInfo::new(
            lk_proto::SERVICE_TYPE,
            &self.instance,
            &self.host,
            addresses.as_slice(),
            advertisement.port,
            txt.as_slice(),
        )?;
        service.set_interfaces(advertisement.interfaces.keys().cloned().map(IfKind::Name).collect());
        Ok(service)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How often the library's threads have gone to sleep, which is how often they had woken up.
    fn wakeups() -> Result<u64> {
        let mut total = 0;
        for task in std::fs::read_dir("/proc/self/task")? {
            let Ok(status) = std::fs::read_to_string(task?.path().join("status")) else { continue };
            let value = |name: &str| status.lines().find_map(|line| line.strip_prefix(name)).map(str::trim);
            if value("Name:") == Some("mDNS_daemon") {
                total += value("voluntary_ctxt_switches:").unwrap_or_default().parse::<u64>()?;
            }
        }
        Ok(total)
    }

    #[test]
    fn the_library_sleeps_when_nothing_happens() -> Result<()> {
        // Not the usual port, so that the network has nothing to say.
        let daemon = quiet(ServiceDaemon::new_with_port(53530)?)?;
        // The first check of addresses comes after five seconds.
        std::thread::sleep(Duration::from_secs(6));
        let before = wakeups()?;
        assert!(before > 0, "the thread has another name now");
        std::thread::sleep(Duration::from_secs(1));
        let count = wakeups()? - before;
        assert!(count < 20, "{count} wakeups in a second");
        daemon.shutdown()?.recv_timeout(Duration::from_secs(2))?;
        Ok(())
    }

    #[test]
    fn dns_sd_records_follow_the_pairing_state() -> Result<()> {
        let identity = ServiceIdentity::new("test-PC", [0x12; 32]);
        let ip = "192.168.0.2".parse()?;
        let mut advertisement = Advertisement {
            interfaces: BTreeMap::from([("eth0".into(), BTreeSet::from([ip]))]),
            port: 12345,
            pair_open: true,
        };
        let service = identity.service(&advertisement)?;
        assert_eq!(service.get_fullname(), "test-PC._linkable2._tcp.local.");
        assert_eq!(service.get_port(), 12345);
        assert!(service.get_addresses().contains(&ip));
        assert_eq!(service.get_property_val_str("v"), Some("2"));
        assert_eq!(service.get_property_val_str("name"), Some("test-PC"));
        assert_eq!(service.get_property_val_str("id"), Some("1212121212121212"));
        assert_eq!(service.get_property_val_str("pair"), Some("1"));
        let dotted = ServiceIdentity::new(&format!("pc.home {}", "ä".repeat(60)), [0x12; 32]);
        let service = dotted.service(&advertisement)?;
        let instance = service.get_fullname().strip_suffix("._linkable2._tcp.local.").unwrap_or_default();
        assert!(instance.starts_with("pc-home ä") && !instance.contains('.') && instance.len() <= 56);
        assert!(service.get_property_val_str("name").is_some_and(|name| name.starts_with("pc.home ä")));
        advertisement.pair_open = false;
        assert!(identity.service(&advertisement)?.get_property("pair").is_none());
        Ok(())
    }
}
