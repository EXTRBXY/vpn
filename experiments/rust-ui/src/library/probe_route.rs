//! TCP-проверка идёт через физический адаптер, а не через TUN.
//! Иначе стек туннеля закрывает рукопожатие локально и показывает ~1 мс.
use std::{
    io,
    net::{IpAddr, SocketAddr},
};
use tokio::net::TcpStream;

pub(super) fn local_destination(ip: IpAddr) -> bool {
    ip.is_loopback()
        || ip.is_unspecified()
        || match ip {
            IpAddr::V4(v4) => v4.is_private() || v4.is_link_local() || v4.is_broadcast(),
            IpAddr::V6(v6) => v6.is_unique_local() || v6.is_unicast_link_local(),
        }
}

pub(super) async fn connect(addr: SocketAddr) -> io::Result<TcpStream> {
    if local_destination(addr.ip()) {
        return TcpStream::connect(addr).await;
    }
    #[cfg(windows)]
    {
        windows::connect(addr).await
    }
    #[cfg(not(windows))]
    {
        TcpStream::connect(addr).await
    }
}

#[cfg(windows)]
mod windows {
    use super::*;
    use std::{mem::size_of, os::windows::io::AsRawSocket, ptr::null};
    use tokio::net::TcpSocket;
    use windows_sys::Win32::{
        Foundation::{ERROR_BUFFER_OVERFLOW, NO_ERROR},
        NetworkManagement::{
            IpHelper::{
                GAA_FLAG_INCLUDE_GATEWAYS, GetAdaptersAddresses, IF_TYPE_PPP,
                IF_TYPE_SOFTWARE_LOOPBACK, IF_TYPE_TUNNEL, IP_ADAPTER_ADDRESSES_LH,
            },
            Ndis::IfOperStatusUp,
        },
        Networking::WinSock::{
            AF_UNSPEC, IP_UNICAST_IF, IPPROTO_IP, IPPROTO_IPV6, IPV6_UNICAST_IF, SOCKET, setsockopt,
        },
    };

    #[derive(Clone, Copy)]
    struct Physical {
        v4_index: u32,
        v6_index: u32,
        metric: u32,
        gateway: bool,
    }

    pub(super) async fn connect(addr: SocketAddr) -> io::Result<TcpStream> {
        match physical() {
            Some(iface) => connect_on(addr, iface).await,
            None if tun_present() => Err(io::Error::other("Нет физического адаптера для проверки")),
            None => TcpStream::connect(addr).await,
        }
    }

    #[cfg(test)]
    pub(super) fn lookup_ok() -> bool {
        let _ = adapters();
        true
    }

    async fn connect_on(addr: SocketAddr, iface: Physical) -> io::Result<TcpStream> {
        let socket = if addr.is_ipv4() {
            TcpSocket::new_v4()?
        } else {
            TcpSocket::new_v6()?
        };
        let index = if addr.is_ipv4() {
            iface.v4_index
        } else if iface.v6_index != 0 {
            iface.v6_index
        } else {
            iface.v4_index
        };
        set_unicast_if(&socket, addr.is_ipv4(), index)?;
        socket.connect(addr).await
    }

    fn set_unicast_if(socket: &TcpSocket, ipv4: bool, index: u32) -> io::Result<()> {
        // Для IPv4 индекс интерфейса задаётся в сетевом порядке байт, для IPv6 — в машинном.
        let value = if ipv4 { index.to_be() } else { index };
        let rc = unsafe {
            setsockopt(
                socket.as_raw_socket() as SOCKET,
                if ipv4 { IPPROTO_IP } else { IPPROTO_IPV6 },
                if ipv4 { IP_UNICAST_IF } else { IPV6_UNICAST_IF },
                &value as *const u32 as *const u8,
                size_of::<u32>() as i32,
            )
        };
        if rc == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    fn physical() -> Option<Physical> {
        adapters()
            .into_iter()
            .filter_map(|(_, physical, _)| physical)
            .min_by_key(|iface| (!iface.gateway, iface.metric, iface.v4_index))
    }

    fn tun_present() -> bool {
        adapters().into_iter().any(|(_, _, tun)| tun)
    }

    fn adapters() -> Vec<(u32, Option<Physical>, bool)> {
        let mut size = 16 * 1024u32;
        let mut buf = vec![0u8; size as usize];
        loop {
            let rc = unsafe {
                GetAdaptersAddresses(
                    AF_UNSPEC as u32,
                    GAA_FLAG_INCLUDE_GATEWAYS,
                    null(),
                    buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH,
                    &mut size,
                )
            };
            if rc == NO_ERROR {
                break;
            }
            if rc != ERROR_BUFFER_OVERFLOW || size as usize <= buf.len() {
                return Vec::new();
            }
            buf.resize(size as usize, 0);
        }
        let mut out = Vec::new();
        let mut current = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
        while !current.is_null() {
            let adapter = unsafe { &*current };
            let name = wide(adapter.FriendlyName);
            let description = wide(adapter.Description);
            let tun = is_tun(&name, &description, adapter.IfType);
            let physical = (!tun && usable(adapter, &name, &description)).then_some(Physical {
                v4_index: unsafe { adapter.Anonymous1.Anonymous.IfIndex },
                v6_index: adapter.Ipv6IfIndex,
                metric: adapter.Ipv4Metric,
                gateway: !adapter.FirstGatewayAddress.is_null(),
            });
            out.push((
                unsafe { adapter.Anonymous1.Anonymous.IfIndex },
                physical,
                tun && adapter.OperStatus == IfOperStatusUp,
            ));
            current = adapter.Next;
        }
        out
    }

    fn usable(adapter: &IP_ADAPTER_ADDRESSES_LH, name: &str, description: &str) -> bool {
        adapter.OperStatus == IfOperStatusUp
            && adapter.IfType != IF_TYPE_SOFTWARE_LOOPBACK
            && adapter.IfType != IF_TYPE_TUNNEL
            && adapter.IfType != IF_TYPE_PPP
            && !adapter.FirstUnicastAddress.is_null()
            && !is_virtual(name, description)
    }

    fn is_tun(name: &str, description: &str, if_type: u32) -> bool {
        name.starts_with("NothingVpn")
            || contains_ignore_case(description, "sing-tun")
            || contains_ignore_case(description, "wintun")
            || if_type == IF_TYPE_TUNNEL
    }

    fn is_virtual(name: &str, description: &str) -> bool {
        contains_ignore_case(name, "vethernet")
            || contains_ignore_case(description, "hyper-v")
            || contains_ignore_case(description, "wsl")
            || contains_ignore_case(description, "bluetooth")
            || contains_ignore_case(description, "virtual")
    }

    fn contains_ignore_case(text: &str, needle: &str) -> bool {
        text.to_ascii_lowercase()
            .contains(&needle.to_ascii_lowercase())
    }

    fn wide(ptr: *const u16) -> String {
        if ptr.is_null() {
            return String::new();
        }
        let mut len = 0;
        unsafe {
            while *ptr.add(len) != 0 {
                len += 1;
            }
            String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};

    #[test]
    fn loopback_and_lan_stay_on_the_os_route() {
        assert!(local_destination(IpAddr::V4(Ipv4Addr::LOCALHOST)));
        assert!(local_destination(IpAddr::V4(Ipv4Addr::new(
            192, 168, 88, 1
        ))));
        assert!(local_destination(IpAddr::V6(Ipv6Addr::LOCALHOST)));
        assert!(!local_destination(IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1))));
        assert!(!local_destination(IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8))));
    }

    #[cfg(windows)]
    #[test]
    fn physical_adapter_lookup_does_not_panic() {
        assert!(windows::lookup_ok());
    }
}
