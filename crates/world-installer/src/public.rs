//! Downloads a user-chosen zip from the public internet only.
//!
//! - Every URL, redirects included, is HTTPS without credentials.
//! - Hosts that name localhost or a private network are refused before
//!   lookup; every resolved address must be public, so DNS cannot point a
//!   public name at a private address.
//! - No proxy is used, so the check covers the real connection.
//! - A server that sends nothing for [`STALL`] fails the download, even in
//!   the middle of the body.
//! - Errors never quote a URL, which may carry a signed token.
use std::io::{self, Read};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::Duration;
use ureq::http::Uri;
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{DefaultConnector, NextTimeout};

/// Redirects followed before giving up.
const MAX_REDIRECTS: usize = 5;

/// The longest a single network read or write may wait. Restarts with
/// every read, so slow but steady downloads keep going.
pub(crate) const STALL: Duration = Duration::from_secs(60);

/// The longest URL accepted.
const MAX_URL: usize = 4096;

const PRIVATE: &str = "local and private network addresses are not allowed";

fn refused(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, message)
}

/// Fails unless `url` is an HTTPS URL without credentials whose host could
/// be public.
pub(crate) fn check_url(url: &str) -> io::Result<()> {
    if url.len() > MAX_URL {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "the URL is too long"));
    }
    let uri: Uri = url.parse().map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "not a valid URL"))?;
    if uri.scheme_str() != Some("https") {
        return Err(refused("downloads must use HTTPS"));
    }
    let authority = uri.authority().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "not a valid URL"))?;
    if authority.as_str().contains('@') {
        return Err(refused("URLs with a user name or password are not allowed"));
    }
    if public_host(authority.host()) { Ok(()) } else { Err(refused(PRIVATE)) }
}

/// `host` is a public IP address, or a name that is not local by its form.
fn public_host(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    let host = host.strip_suffix('.').unwrap_or(&host);
    if let Some(literal) = host.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')) {
        return literal.parse().is_ok_and(|ip| public_ip(IpAddr::V6(ip)));
    }
    if let Ok(ip) = host.parse::<Ipv4Addr>() {
        return public_ip(IpAddr::V4(ip));
    }
    let Some((_, top)) = host.rsplit_once('.') else {
        // A single label resolves through the local search domains.
        return false;
    };
    // A numeric top label is a shorthand IPv4 address such as `127.1`.
    let local = ["localhost", "local", "internal", "lan", "home", "corp", "intranet"];
    !top.bytes().all(|b| b.is_ascii_digit()) && !local.contains(&top) && !host.ends_with(".home.arpa")
}

/// `ip` is routable on the public internet.
pub(crate) fn public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => public_v4(ip),
        IpAddr::V6(ip) => public_v6(ip),
    }
}

fn public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !matches!(
        (a, b, c),
        (0, ..) // this network
            | (10, ..)
            | (100, 64..=127, _) // carrier-grade NAT
            | (127, ..)
            | (169, 254, _)
            | (172, 16..=31, _)
            | (192, 0, 0) // protocol assignments
            | (192, 0, 2) // documentation
            | (192, 88, 99) // 6to4 relay
            | (192, 168, _)
            | (198, 18..=19, _) // benchmarking
            | (198, 51, 100)
            | (203, 0, 113)
            | (224..=255, ..) // multicast, reserved and broadcast
    )
}

fn public_v6(ip: Ipv6Addr) -> bool {
    let s = ip.segments();
    let embedded = |high: u16, low: u16| public_v4(Ipv4Addr::from((u32::from(high) << 16) | u32::from(low)));
    if let Some(v4) = ip.to_ipv4_mapped() {
        return public_v4(v4);
    }
    match s {
        // NAT64 carries an IPv4 address.
        [0x64, 0xff9b, 0, 0, 0, 0, high, low] => embedded(high, low),
        // 6to4 carries one too.
        [0x2002, high, low, ..] => embedded(high, low),
        // IETF assignments, Teredo and ORCHID, then documentation.
        [0x2001, second, ..] if second < 0x200 => false,
        [0x2001, 0xdb8, ..] => false,
        // Only global unicast remains: no loopback, unique-local,
        // link-local or multicast.
        [first, ..] => first & 0xe000 == 0x2000,
    }
}

/// Wraps the system resolver, refusing any private address.
#[derive(Debug, Default)]
struct PublicResolver(DefaultResolver);

impl Resolver for PublicResolver {
    fn resolve(&self, uri: &Uri, config: &ureq::config::Config, timeout: NextTimeout) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let addresses = self.0.resolve(uri, config, timeout)?;
        if addresses.iter().all(|address| public_ip(address.ip())) {
            Ok(addresses)
        } else {
            Err(ureq::Error::Io(refused(PRIVATE)))
        }
    }
}

/// The checked absolute URL a redirect from `current` to `location` names.
pub(crate) fn redirect(current: &str, location: &str) -> io::Result<String> {
    let current: Uri = current.parse().map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "not a valid URL"))?;
    let authority = current.authority().map(|authority| authority.as_str()).unwrap_or_default();
    let next = if let Some(rest) = location.strip_prefix("//") {
        format!("https://{rest}")
    } else if location.starts_with('/') {
        format!("https://{authority}{location}")
    } else if location.parse::<Uri>().is_ok_and(|uri| uri.scheme().is_some()) {
        location.to_owned()
    } else {
        let folder = current.path().rsplit_once('/').map_or("", |(folder, _)| folder);
        format!("https://{authority}{folder}/{location}")
    };
    check_url(&next).map_err(|error| io::Error::new(error.kind(), format!("redirect refused: {error}")))?;
    Ok(next)
}

/// Why a request failed, without the URL that some variants carry.
fn failure(error: ureq::Error) -> io::Error {
    match error {
        ureq::Error::Io(error) => error,
        ureq::Error::StatusCode(code) => io::Error::other(format!("the server answered HTTP {code}")),
        ureq::Error::Timeout(ureq::Timeout::PerRead | ureq::Timeout::PerWrite) => {
            io::Error::new(io::ErrorKind::TimedOut, format!("the download stalled for {} seconds", STALL.as_secs()))
        }
        ureq::Error::Timeout(_) => io::Error::new(io::ErrorKind::TimedOut, "the download timed out"),
        ureq::Error::HostNotFound => io::Error::new(io::ErrorKind::NotFound, "the download's server was not found"),
        ureq::Error::RequireHttpsOnly(_) => refused("downloads must use HTTPS"),
        ureq::Error::ConnectionFailed => io::Error::new(io::ErrorKind::ConnectionRefused, "could not connect to the download's server"),
        _ => io::Error::other("the download failed"),
    }
}

/// Reads a response body, reporting ureq's errors, such as a stall, like
/// [`failure`] does.
struct Body<R>(R);

impl<R: Read> Read for Body<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.0.read(buffer).map_err(|error| {
            if !error.get_ref().is_some_and(|inner| inner.is::<ureq::Error>()) {
                return error;
            }
            match error.into_inner().map(|inner| inner.downcast::<ureq::Error>()) {
                Some(Ok(inner)) => failure(*inner),
                _ => io::Error::other("the download failed"),
            }
        })
    }
}

fn config() -> ureq::config::Config {
    ureq::Agent::config_builder()
        .https_only(true)
        .proxy(None)
        .max_redirects(0)
        .timeout_resolve(Some(Duration::from_secs(30)))
        .timeout_connect(Some(Duration::from_secs(30)))
        .timeout_recv_response(Some(Duration::from_secs(60)))
        .timeout_per_read(Some(STALL))
        .timeout_per_write(Some(STALL))
        .build()
}

/// GET `url` after [`check_url`], checking each redirect the same way.
pub(crate) fn get(url: &str) -> io::Result<Box<dyn Read + Send>> {
    let agent = ureq::Agent::with_parts(config(), DefaultConnector::default(), PublicResolver::default());
    check_url(url)?;
    let mut url = url.to_owned();
    for _ in 0..=MAX_REDIRECTS {
        let response = agent.get(url.as_str()).call().map_err(failure)?;
        let status = response.status();
        if status.is_redirection() {
            let location = response.headers().get("location").and_then(|value| value.to_str().ok());
            let location = location.ok_or_else(|| io::Error::other("a redirect named no location"))?;
            url = redirect(&url, location)?;
            continue;
        }
        if !status.is_success() {
            return Err(io::Error::other(format!("the server answered HTTP {}", status.as_u16())));
        }
        if response.body().content_length().is_some_and(|length| length > crate::MAX_DOWNLOAD) {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("the download is larger than {} MB", crate::MAX_DOWNLOAD >> 20)));
        }
        return Ok(Box::new(Body(response.into_body().into_reader())));
    }
    Err(io::Error::other("the download redirected too many times"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_read_and_write_has_a_stall_limit() {
        let config = config();
        assert_eq!((config.timeout_per_read(), config.timeout_per_write()), (Some(STALL), Some(STALL)));
        assert!(config.https_only() && config.proxy().is_none() && config.max_redirects() == 0);
        let timeouts = config.timeouts();
        assert!(timeouts.resolve.is_some() && timeouts.connect.is_some() && timeouts.recv_response.is_some());
    }

    /// Fails its first read with `error`.
    struct Failing(Option<io::Error>);

    impl Read for Failing {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(self.0.take().unwrap())
        }
    }

    #[test]
    fn a_stalled_body_read_reports_a_stall_without_the_url() {
        let stalled = ureq::Error::Timeout(ureq::Timeout::PerRead).into_io();
        let error = Body(Failing(Some(stalled))).read(&mut [0; 8]).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert_eq!(error.to_string(), "the download stalled for 60 seconds");

        let quoted = ureq::Error::BadUri("https://example.com/?token=secret".into()).into_io();
        let error = Body(Failing(Some(quoted))).read(&mut [0; 8]).unwrap_err();
        assert_eq!(error.to_string(), "the download failed");

        let plain = io::Error::new(io::ErrorKind::ConnectionReset, "reset");
        let error = Body(Failing(Some(plain))).read(&mut [0; 8]).unwrap_err();
        assert_eq!((error.kind(), error.to_string().as_str()), (io::ErrorKind::ConnectionReset, "reset"));
    }
}
