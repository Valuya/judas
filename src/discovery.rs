//! Finding the camera on the local network: its address changes when the router says so.

use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::thread;
use std::time::Duration;

use crate::session::{STREAM_PORT, is_camera};

const PROBE_TIMEOUT: Duration = Duration::from_millis(1200);
/// A battery camera saves power between two radio beacons and can miss a first call.
const PROBE_ATTEMPTS: usize = 2;
/// Asking for every address at once overflows the system's address resolution.
const PROBE_SPACING: Duration = Duration::from_millis(4);

/// Every Tapo camera awake on this computer's /24 network.
pub fn find_cameras() -> io::Result<Vec<SocketAddr>> {
    let [a, b, c, own] = local_address()?.octets();
    let probes: Vec<_> = (1..=254)
        .filter(|host| *host != own)
        .map(|host| SocketAddr::from((Ipv4Addr::new(a, b, c, host), STREAM_PORT)))
        .map(|address| {
            thread::sleep(PROBE_SPACING);
            thread::spawn(move || {
                (0..PROBE_ATTEMPTS)
                    .any(|_| is_camera(address, PROBE_TIMEOUT))
                    .then_some(address)
            })
        })
        .collect();
    Ok(probes
        .into_iter()
        .filter_map(|probe| probe.join().ok().flatten())
        .collect())
}

/// The address this computer uses on its main network.
fn local_address() -> io::Result<Ipv4Addr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    // Connecting a UDP socket picks a route; it sends nothing.
    socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9))?;
    match socket.local_addr()?.ip() {
        IpAddr::V4(address) => Ok(address),
        IpAddr::V6(_) => Err(io::ErrorKind::Unsupported.into()),
    }
}
