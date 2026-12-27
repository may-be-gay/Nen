//! Shared by Nen and its Windows tracker client. Never use index zero (the
//! system default). AdapterName survives a rename, unlike the friendly name.
use socket2::{Domain, Socket, Type};
use std::{
    ffi::CStr,
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    os::windows::io::AsRawSocket,
    ptr,
};
use windows_sys::Win32::{
    Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_NO_DATA},
    NetworkManagement::{Dns::*, IpHelper::*, Ndis::*},
    Networking::WinSock::*,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Adapter {
    pub id: String,
    pub name: String,
    pub addresses: Vec<IpAddr>,
    pub up: bool,
    indices: [u32; 2],
    luid: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Source {
    pub ip: IpAddr,
    index: u32,
    luid: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Route(pub [Option<Source>; 2]);

#[cfg(test)]
pub(crate) fn test_adapter() -> Adapter {
    let mut index = 0;
    let mut luid = NET_LUID_LH::default();
    // SAFETY: these calls only fill the supplied interface index and LUID.
    let value = unsafe {
        assert_eq!(
            GetBestInterface(u32::from_ne_bytes(Ipv4Addr::LOCALHOST.octets()), &mut index),
            0
        );
        assert_eq!(ConvertInterfaceIndexToLuid(index, &mut luid), 0);
        luid.Value
    };
    Adapter {
        id: "test-loopback".into(),
        name: "Test adapter".into(),
        addresses: vec![Ipv4Addr::LOCALHOST.into(), Ipv6Addr::LOCALHOST.into()],
        up: true,
        indices: [index; 2],
        luid: value,
    }
}

pub fn unavailable() -> io::Error {
    io::Error::new(
        io::ErrorKind::AddrNotAvailable,
        "The selected network interface or IP address is unavailable.",
    )
}

/// Reject automatic local-only addresses and addresses that Windows has
/// not finished assigning. Do not filter VPNs, virtual NICs or private IPs.
fn usable(ip: IpAddr) -> bool {
    !ip.is_unspecified()
        && !ip.is_loopback()
        && !ip.is_multicast()
        && match ip {
            IpAddr::V4(v) => !v.is_link_local() && !v.is_broadcast(),
            IpAddr::V6(v) => !v.is_unicast_link_local() && v.to_ipv4_mapped().is_none(),
        }
}

pub fn enumerate() -> io::Result<Vec<Adapter>> {
    let mut bytes = 15 * 1024u32;
    // The default list is limited to adapters with an IP stack. Including
    // every NDIS component adds Windows packet filters and debug devices.
    let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    for _ in 0..4 {
        // The variable-length list and all its pointers belong to this aligned buffer.
        let mut buffer = vec![0u64; (bytes as usize).div_ceil(8)];
        let mut item = buffer.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        let mut rows = Vec::new();
        // SAFETY: GetAdaptersAddresses initializes the linked list on success.
        // Copy each string and IP while the buffer is alive. Check the address
        // family and length before accessing a SOCKADDR_IN or SOCKADDR_IN6.
        unsafe {
            match GetAdaptersAddresses(AF_UNSPEC as u32, flags, ptr::null(), item, &mut bytes) {
                ERROR_BUFFER_OVERFLOW => continue,
                ERROR_NO_DATA => return Ok(rows),
                0 => {}
                e => return Err(io::Error::from_raw_os_error(e as i32)),
            }
            while let Some(a) = item.as_ref() {
                item = a.Next;
                if a.IfType == IF_TYPE_SOFTWARE_LOOPBACK
                    || a.AdapterName.is_null()
                    || a.FriendlyName.is_null()
                {
                    continue;
                }
                let id = CStr::from_ptr(a.AdapterName.cast())
                    .to_string_lossy()
                    .into_owned();
                let mut len = 0;
                while *a.FriendlyName.add(len) != 0 {
                    len += 1;
                }
                let name =
                    String::from_utf16_lossy(std::slice::from_raw_parts(a.FriendlyName, len));
                if id.is_empty() || name.is_empty() {
                    continue;
                }
                let indices = [a.Anonymous1.Anonymous.IfIndex, a.Ipv6IfIndex];
                let mut addresses = Vec::new();
                let mut addr = a.FirstUnicastAddress;
                while let Some(u) = addr.as_ref() {
                    addr = u.Next;
                    if u.DadState != IpDadStatePreferred || u.ValidLifetime == 0 {
                        continue;
                    }
                    let ptr = u.Address.lpSockaddr;
                    let size = u.Address.iSockaddrLength;
                    if ptr.is_null() || size < size_of::<SOCKADDR>() as i32 {
                        continue;
                    }
                    let ip = match (*ptr).sa_family {
                        AF_INET if size >= size_of::<SOCKADDR_IN>() as i32 => {
                            let v = (*ptr.cast::<SOCKADDR_IN>()).sin_addr.S_un.S_addr;
                            IpAddr::V4(Ipv4Addr::from(v.to_ne_bytes()))
                        }
                        AF_INET6 if size >= size_of::<SOCKADDR_IN6>() as i32 => IpAddr::V6(
                            Ipv6Addr::from((*ptr.cast::<SOCKADDR_IN6>()).sin6_addr.u.Byte),
                        ),
                        _ => continue,
                    };
                    if usable(ip) && indices[ip.is_ipv6() as usize] != 0 && !addresses.contains(&ip)
                    {
                        addresses.push(ip);
                    }
                }
                rows.push(Adapter {
                    id,
                    name,
                    addresses,
                    up: a.OperStatus == IfOperStatusUp,
                    indices,
                    luid: a.Luid.Value,
                });
            }
        }
        rows.sort_by_cached_key(|a| (!a.up || a.addresses.is_empty(), a.name.to_lowercase()));
        return Ok(rows);
    }
    Err(unavailable())
}

impl Adapter {
    pub fn route(&self, pin: Option<IpAddr>) -> Option<Route> {
        if !self.up {
            return None;
        }
        let mut sources = [None; 2];
        for &ip in &self.addresses {
            let family = ip.is_ipv6() as usize;
            let index = self.indices[family];
            if index != 0 && pin.is_none_or(|p| p == ip) {
                sources[family].get_or_insert(Source {
                    ip,
                    index,
                    luid: self.luid,
                });
            }
        }
        sources
            .iter()
            .any(Option::is_some)
            .then_some(Route(sources))
    }
}

impl Route {
    pub fn source(self, ip: IpAddr) -> io::Result<Source> {
        self.0[ip.is_ipv6() as usize].ok_or_else(unavailable)
    }
}

impl Source {
    fn check_index(self) -> io::Result<()> {
        let mut current = NET_LUID_LH::default();
        // A short-lived interface index can be reused after a VPN disappears.
        // SAFETY: current is a writable NET_LUID. Read it only on success.
        if self.index == 0
            || unsafe {
                ConvertInterfaceIndexToLuid(self.index, &mut current) != 0
                    || current.Value != self.luid
            }
        {
            return Err(unavailable());
        }
        Ok(())
    }

    pub fn socket(self, kind: Type) -> io::Result<Socket> {
        self.check_index()?;
        let local = SocketAddr::new(self.ip, 0);
        let socket = Socket::new(Domain::for_address(local), kind, None)?;
        // Winsock accepts the IPv4 interface index in network byte order.
        // The IPv6 option takes host byte order. Bind the source IP as well.
        let (level, option, index) = match local {
            SocketAddr::V4(_) => (IPPROTO_IP, IP_UNICAST_IF, self.index.to_be()),
            SocketAddr::V6(_) => (IPPROTO_IPV6, IPV6_UNICAST_IF, self.index),
        };
        // SAFETY: socket owns a live Winsock handle and index is a DWORD.
        unsafe {
            if setsockopt(
                socket.as_raw_socket() as _,
                level,
                option,
                ptr::from_ref(&index).cast(),
                size_of::<u32>() as _,
            ) != 0
            {
                return Err(io::Error::from_raw_os_error(WSAGetLastError()));
            }
        }
        socket.bind(&local.into())?;
        self.check_index()?;
        Ok(socket)
    }

    /// Run on a blocking worker. Do not fall back to getaddrinfo, LLMNR or NetBIOS.
    pub fn lookup(self, name: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
        if name.is_empty()
            || name.len() > 254
            || !name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b".-_".contains(&c))
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.check_index()?;
        let wide = name.encode_utf16().chain([0]).collect::<Vec<_>>();
        let query = DNS_QUERY_REQUEST {
            Version: DNS_QUERY_REQUEST_VERSION1,
            QueryName: wide.as_ptr(),
            QueryType: if self.ip.is_ipv4() {
                DNS_TYPE_A
            } else {
                DNS_TYPE_AAAA
            },
            QueryOptions: (DNS_QUERY_NO_MULTICAST | DNS_QUERY_NO_NETBT | DNS_QUERY_TREAT_AS_FQDN)
                as _,
            InterfaceIndex: self.index,
            ..Default::default()
        };
        let mut result = DNS_QUERY_RESULT {
            Version: DNS_QUERY_RESULTS_VERSION1,
            ..Default::default()
        };
        let mut ips = Vec::new();
        // SAFETY: no callback, so the request is synchronous. Each returned
        // record is inspected by type, then the complete list is freed once.
        unsafe {
            let status = DnsQueryEx(&query, &mut result, ptr::null_mut());
            let mut item = result.pQueryRecords;
            if status == 0 && result.QueryStatus == 0 {
                while let Some(record) = item.as_ref() {
                    item = record.pNext;
                    if record.wType != query.QueryType {
                        continue;
                    }
                    let ip = match record.wType {
                        DNS_TYPE_A if record.wDataLength >= 4 => {
                            IpAddr::V4(Ipv4Addr::from(record.Data.A.IpAddress.to_ne_bytes()))
                        }
                        DNS_TYPE_AAAA if record.wDataLength >= 16 => {
                            IpAddr::V6(Ipv6Addr::from(record.Data.AAAA.Ip6Address.IP6Byte))
                        }
                        _ => continue,
                    };
                    if usable(ip) {
                        ips.push(SocketAddr::new(ip, port));
                    }
                }
            }
            if !result.pQueryRecords.is_null() {
                DnsFree(result.pQueryRecords.cast(), DnsFreeRecordList);
            }
        }
        if ips.is_empty() {
            return Err(io::ErrorKind::NotFound.into());
        }
        Ok(ips)
    }
}
