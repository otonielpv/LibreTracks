//! This device's address on the local network, for the URLs and QR codes other
//! devices open (the remote, network sessions, redundancy).
//!
//! Asking the system for its route is not enough: a stage router or a mixer's
//! Wi-Fi often hands out addresses without a default gateway, and then there
//! is no route out of the subnet and the question fails even though the
//! network works. So the interfaces are listed, and the route only breaks ties.

use std::net::{IpAddr, Ipv4Addr, UdpSocket};

/// One network this device is on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanAddress {
    /// As the system calls it: «Wi-Fi», «Ethernet», `en0`.
    pub interface: String,
    pub ip: Ipv4Addr,
}

/// The address other devices on the LAN most likely reach this one at. None
/// when there is no network. Cheap enough to ask each time it is shown: the
/// Wi-Fi can change while the app is open.
pub fn local_ip() -> Option<IpAddr> {
    local_addresses().first().map(|address| IpAddr::V4(address.ip))
}

/// Every network another device could come in through, most likely first.
/// Only the user knows which one the phone is on (internet by cable, the
/// mixer by Wi-Fi), so whoever shows an address should offer them all.
pub fn local_addresses() -> Vec<LanAddress> {
    let routed = routed_ip();
    let candidates = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter(|interface| {
            matches!(
                interface.oper_status,
                if_addrs::IfOperStatus::Up | if_addrs::IfOperStatus::Unknown
            )
        })
        .filter_map(|interface| match interface.ip() {
            IpAddr::V4(ip) => Some(Candidate {
                ip,
                off_lan: interface.is_p2p() || is_off_lan_name(&interface.name),
                interface: interface.name,
            }),
            IpAddr::V6(_) => None,
        })
        .collect();
    rank(candidates, routed)
}

#[derive(Debug, Clone)]
struct Candidate {
    interface: String,
    ip: Ipv4Addr,
    /// A VPN, a virtual machine's network, mobile data: nobody on the LAN
    /// gets here through it.
    off_lan: bool,
}

impl Candidate {
    /// 169.254.x.x is what a card gets when no DHCP answered: only right for
    /// two devices on a bare cable.
    fn is_last_resort(&self) -> bool {
        self.off_lan || self.ip.is_link_local()
    }
}

fn usable(ip: &Ipv4Addr) -> bool {
    !ip.is_unspecified() && !ip.is_loopback()
}

fn rank(mut candidates: Vec<Candidate>, routed: Option<Ipv4Addr>) -> Vec<LanAddress> {
    candidates.retain(|candidate| usable(&candidate.ip));
    // Last resorts only when there is nothing better: next to a real network
    // they are addresses that do not work.
    if candidates.iter().any(|candidate| !candidate.is_last_resort()) {
        candidates.retain(|candidate| !candidate.is_last_resort());
    }
    // `false` sorts first; on a full tie the system's order stays.
    candidates.sort_by_key(|candidate| {
        (
            candidate.off_lan,
            candidate.ip.is_link_local(),
            Some(candidate.ip) != routed,
            !candidate.ip.is_private(),
        )
    });
    if candidates.is_empty() {
        // The interfaces could not be listed: the route is all there is.
        return routed
            .filter(usable)
            .map(|ip| LanAddress {
                interface: String::new(),
                ip,
            })
            .into_iter()
            .collect();
    }
    candidates
        .into_iter()
        .map(|candidate| LanAddress {
            interface: candidate.interface,
            ip: candidate.ip,
        })
        .collect()
}

/// The source address the system would use to leave the machine. Nothing is
/// sent (UDP `connect` only picks a route).
fn routed_ip() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket
        .connect((Ipv4Addr::new(192, 168, 255, 255), 9))
        .ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) => Some(ip),
        IpAddr::V6(_) => None,
    }
}

/// By name, as Windows («vEthernet (WSL)»), Linux, macOS and the phones call
/// them.
fn is_off_lan_name(name: &str) -> bool {
    const ANYWHERE: [&str; 11] = [
        "vethernet", "virtualbox", "vmware", "hyper-v", "docker", "tailscale", "zerotier",
        "wireguard", "openvpn", "hamachi", "radmin",
    ];
    const PREFIXES: [&str; 11] = [
        "br-", "veth", "virbr", "vboxnet", "vmnet", "utun", "tun", "tap", "rmnet", "ccmni",
        "pdp_ip",
    ];
    let name = name.to_lowercase();
    ANYWHERE.iter().any(|part| name.contains(part))
        || PREFIXES.iter().any(|prefix| name.starts_with(prefix))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on(interface: &str, ip: [u8; 4]) -> Candidate {
        Candidate {
            interface: interface.into(),
            ip: ip.into(),
            off_lan: is_off_lan_name(interface),
        }
    }

    fn choose(candidates: &[Candidate], routed: Option<Ipv4Addr>) -> Option<Ipv4Addr> {
        rank(candidates.to_vec(), routed).first().map(|address| address.ip)
    }

    fn ip(octets: [u8; 4]) -> Option<Ipv4Addr> {
        Some(octets.into())
    }

    /// The field report: Windows on a Wi-Fi with no default gateway showed
    /// http://127.0.0.1:3030 in the remote's panel and QR.
    #[test]
    fn a_wifi_without_gateway_has_an_address() {
        let list = [
            on("Loopback Pseudo-Interface 1", [127, 0, 0, 1]),
            on("Wi-Fi", [192, 168, 1, 10]),
        ];
        assert_eq!(choose(&list, None), ip([192, 168, 1, 10]));
    }

    #[test]
    fn virtual_networks_and_unconfigured_cables_come_last() {
        let list = [
            on("vEthernet (WSL)", [172, 20, 0, 1]),
            on("VirtualBox Host-Only Network", [192, 168, 56, 1]),
            on("Ethernet", [169, 254, 10, 4]),
            on("Wi-Fi", [192, 168, 1, 10]),
        ];
        assert_eq!(choose(&list, None), ip([192, 168, 1, 10]));
        // Not even when the system routes through a VPN.
        let vpn = [on("utun4", [10, 8, 0, 2]), on("en0", [192, 168, 1, 10])];
        assert_eq!(choose(&vpn, ip([10, 8, 0, 2])), ip([192, 168, 1, 10]));
    }

    #[test]
    fn two_real_networks_are_both_listed_the_routed_one_first() {
        let list = [
            on("Ethernet", [192, 168, 1, 10]),
            on("Wi-Fi", [10, 0, 0, 7]),
        ];
        assert_eq!(choose(&list, ip([10, 0, 0, 7])), ip([10, 0, 0, 7]));
        let with_vm = [list.to_vec(), vec![on("vEthernet (WSL)", [172, 20, 0, 1])]].concat();
        let names: Vec<String> = rank(with_vm, ip([10, 0, 0, 7]))
            .into_iter()
            .map(|address| address.interface)
            .collect();
        assert_eq!(names, ["Wi-Fi", "Ethernet"]);
    }

    #[test]
    fn the_last_resorts_are_still_used() {
        assert_eq!(
            choose(&[on("Ethernet", [169, 254, 10, 4])], None),
            ip([169, 254, 10, 4])
        );
        assert_eq!(
            choose(&[on("vEthernet (External)", [192, 168, 1, 5])], None),
            ip([192, 168, 1, 5])
        );
        assert_eq!(choose(&[], ip([192, 168, 1, 5])), ip([192, 168, 1, 5]));
    }

    #[test]
    fn without_a_network_there_is_none() {
        assert_eq!(choose(&[on("lo", [127, 0, 0, 1])], ip([127, 0, 0, 1])), None);
    }
}
