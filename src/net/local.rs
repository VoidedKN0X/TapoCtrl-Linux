// SPDX-License-Identifier: GPL-3.0-only
//! The phone's own network (LocalNetwork.kt): its private IPv4 address on Wi-Fi or Ethernet, also while
//! a VPN such as Tailscale is on (VPN, mobile data and USB links are skipped). No Wi-Fi name, no
//! location. Nothing is sent.

use std::net::Ipv4Addr;

/// Wi-Fi (it has a `wireless` or `phy80211` entry) or wired Ethernet (eth*, en*), never a tunnel,
/// mobile data or the USB link to a computer.
fn is_lan_interface(name: &str) -> bool {
    let sys = std::path::Path::new("/sys/class/net").join(name);
    if sys.join("wireless").exists() || sys.join("phy80211").exists() {
        return true;
    }
    (name.starts_with("eth") || name.starts_with("en")) && !sys.join("device/driver/module").read_link().is_ok_and(|m| m.to_string_lossy().contains("g_ether") || m.to_string_lossy().contains("usb_f"))
}

/// 100.64/10: a carrier's or Tailscale's address, never a Wi-Fi subnet to scan.
fn is_shared(a: &Ipv4Addr) -> bool {
    let b = a.octets();
    b[0] == 100 && (64..=127).contains(&b[1])
}

/// This phone's private IPv4 address on Wi-Fi or Ethernet; None when it has none. With the
/// simulated-device mode on (TAPOCTRL_TEST_LOOPBACK=1) it is 127.0.0.1, so "Scan network" only ever
/// looks at the simulated devices and never at the real network.
pub fn wifi_address() -> Option<Ipv4Addr> {
    if crate::net::lan::test_loopback() {
        return Some(Ipv4Addr::LOCALHOST);
    }
    let mut found = None;
    unsafe {
        let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut ifap) != 0 {
            return None;
        }
        let mut cur = ifap;
        while !cur.is_null() {
            let ifa = &*cur;
            cur = ifa.ifa_next;
            if ifa.ifa_addr.is_null() || (*ifa.ifa_addr).sa_family as i32 != libc::AF_INET {
                continue;
            }
            let name = std::ffi::CStr::from_ptr(ifa.ifa_name).to_string_lossy().to_string();
            let sin = &*(ifa.ifa_addr as *const libc::sockaddr_in);
            let ip = Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
            if is_lan_interface(&name) && !ip.is_loopback() && !is_shared(&ip) && crate::net::lan::is_private(&std::net::IpAddr::V4(ip)) {
                found = Some(ip);
                break;
            }
        }
        libc::freeifaddrs(ifap);
    }
    found
}
