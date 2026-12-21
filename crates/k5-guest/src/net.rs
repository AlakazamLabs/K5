//! The VM's network, when it has one (a `public` job). There is no DHCP:
//! the host gives each VM one /30, and the VM reads its address from its
//! own MAC, `06:00:<a>:<b>:<c>:<d>` for `a.b.c.d` (Firecracker's own
//! convention). The gateway is the /30's other host address, the lower one.
//! A MAC of any other form leaves the interface down.

use std::net::Ipv4Addr;

/// The address a MAC carries, and its gateway.
pub fn from_mac(mac: &str) -> Option<(Ipv4Addr, Ipv4Addr)> {
    let b: Vec<u8> = mac.trim().split(':').map(|h| u8::from_str_radix(h, 16).ok().filter(|_| h.len() == 2)).collect::<Option<_>>()?;
    let [0x06, 0x00, a, b, c, d] = b[..] else { return None };
    // Host .2 of the /30, so the gateway is .1.
    (d % 4 == 2).then(|| (Ipv4Addr::new(a, b, c, d), Ipv4Addr::new(a, b, c, d - 1)))
}

fn sockaddr(ip: Ipv4Addr) -> libc::sockaddr {
    let sin = libc::sockaddr_in { sin_family: libc::AF_INET as u16, sin_port: 0, sin_addr: libc::in_addr { s_addr: u32::from(ip).to_be() }, sin_zero: [0; 8] };
    // SAFETY: sockaddr_in and sockaddr are both 16 plain bytes.
    unsafe { std::mem::transmute(sin) }
}

fn ifreq(name: &str) -> libc::ifreq {
    // SAFETY: an all-zero ifreq is valid.
    let mut r: libc::ifreq = unsafe { std::mem::zeroed() };
    for (d, s) in r.ifr_name.iter_mut().take(libc::IFNAMSIZ - 1).zip(name.bytes()) {
        *d = s as libc::c_char;
    }
    r
}

fn ioctl<T>(fd: i32, op: libc::Ioctl, arg: &T, what: &str) -> Result<(), String> {
    // SAFETY: every caller passes the struct its request takes, alive for
    // the call.
    if unsafe { libc::ioctl(fd, op, arg as *const T) } < 0 {
        return Err(format!("{what}: {}", std::io::Error::last_os_error()));
    }
    Ok(())
}

fn with_socket(f: impl FnOnce(i32) -> Result<(), String>) -> Result<(), String> {
    use std::os::fd::AsRawFd;
    let s = std::net::UdpSocket::bind("0.0.0.0:0").map_err(|e| format!("socket: {e}"))?;
    f(s.as_raw_fd())
}

pub fn up(name: &str) -> Result<(), String> {
    with_socket(|fd| {
        let mut r = ifreq(name);
        r.ifr_ifru.ifru_flags = (libc::IFF_UP | libc::IFF_RUNNING) as i16;
        ioctl(fd, libc::SIOCSIFFLAGS, &r, "bring the interface up")
    })
}

/// Address, netmask, up, default route.
pub fn configure(name: &str, ip: Ipv4Addr, gw: Ipv4Addr) -> Result<(), String> {
    with_socket(|fd| {
        let mut r = ifreq(name);
        r.ifr_ifru.ifru_addr = sockaddr(ip);
        ioctl(fd, libc::SIOCSIFADDR, &r, "set the address")?;
        r.ifr_ifru.ifru_netmask = sockaddr(Ipv4Addr::new(255, 255, 255, 252));
        ioctl(fd, libc::SIOCSIFNETMASK, &r, "set the netmask")
    })?;
    up(name)?;
    with_socket(|fd| {
        // SAFETY: an all-zero rtentry is valid.
        let mut rt: libc::rtentry = unsafe { std::mem::zeroed() };
        rt.rt_dst = sockaddr(Ipv4Addr::UNSPECIFIED);
        rt.rt_genmask = sockaddr(Ipv4Addr::UNSPECIFIED);
        rt.rt_gateway = sockaddr(gw);
        rt.rt_flags = libc::RTF_UP | libc::RTF_GATEWAY;
        ioctl(fd, libc::SIOCADDRT, &rt, "set the default route")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mac_carries_the_address() {
        let ip = |s: &str| s.parse::<Ipv4Addr>().unwrap();
        assert_eq!(from_mac("06:00:64:40:00:06\n"), Some((ip("100.64.0.6"), ip("100.64.0.5"))));
        for bad in ["06:d1:c8:f0:c6:48", "06:00:64:40:00:05", "06:00:64:40:00", "", "06:00:64:40:00:6", "06:00:64:40:00:zz"] {
            assert_eq!(from_mac(bad), None, "{bad}");
        }
    }
}
