//! Where the server listens and which names and proxies it accepts.

use likes_core::t;
use std::net::{IpAddr, SocketAddr};

use anyhow::{Context, Result, bail, ensure};
use likes_core::config::WebSettings;

use crate::app::{App, Mode};

/// How likes-server listens; read from the environment.
#[derive(Debug, Clone, PartialEq)]
pub struct ServerConfig {
    pub listen: SocketAddr,
    /// The address people open, e.g. https://likes.example.com: its host name is
    /// accepted, and with https the session cookie is Secure.
    pub public_url: Option<PublicUrl>,
    /// Proxies whose X-Forwarded-For and X-Forwarded-Proto are believed.
    pub trusted_proxies: Vec<IpNet>,
}

pub const ENV_LISTEN: &str = "LIKES_SYNC_LISTEN";

pub const ENV_PUBLIC_URL: &str = "LIKES_SYNC_PUBLIC_URL";

pub const ENV_TRUSTED_PROXIES: &str = "LIKES_SYNC_TRUSTED_PROXIES";

impl ServerConfig {
    pub fn from_env() -> Result<Self> {
        let var =
            |n: &str| std::env::var(n).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        let listen = var(ENV_LISTEN).unwrap_or_else(|| "127.0.0.1:8790".into());
        let listen: SocketAddr = listen
            .parse()
            .with_context(|| t!(cli.bad_listen, name = ENV_LISTEN, listen = listen))?;
        let public_url = var(ENV_PUBLIC_URL)
            .map(|u| PublicUrl::parse(&u))
            .transpose()
            .context(ENV_PUBLIC_URL)?;
        let trusted_proxies = var(ENV_TRUSTED_PROXIES)
            .unwrap_or_else(|| "127.0.0.0/8,::1".into())
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(IpNet::parse)
            .collect::<Result<Vec<_>>>()
            .context(ENV_TRUSTED_PROXIES)?;
        Ok(Self { listen, public_url, trusted_proxies })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PublicUrl {
    pub https: bool,
    /// Lowercase host[:port], without the default port.
    pub authority: String,
    pub url: String,
}

impl PublicUrl {
    pub fn parse(s: &str) -> Result<Self> {
        let s = s.trim();
        let (https, rest) = if let Some(r) = s.strip_prefix("https://") {
            (true, r)
        } else if let Some(r) = s.strip_prefix("http://") {
            (false, r)
        } else {
            bail!(t!(cli.bad_public_url, s = s));
        };
        let authority = norm_authority(rest.split(['/', '?', '#']).next().unwrap_or(""), https);
        ensure!(!authority.is_empty() && !authority.contains('@'), t!(cli.no_host_name, s = s));
        Ok(Self {
            https,
            url: format!("{}://{authority}", if https { "https" } else { "http" }),
            authority,
        })
    }
}

/// host[:port] in lowercase without the scheme's default port.
pub(super) fn norm_authority(a: &str, https: bool) -> String {
    let a = a.trim().to_ascii_lowercase();
    let default = if https { ":443" } else { ":80" };
    a.strip_suffix(default).map(str::to_string).unwrap_or(a)
}

/// An address or a network in CIDR form (10.0.0.0/8, ::1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IpNet {
    addr: IpAddr,
    prefix: u8,
}

impl IpNet {
    pub fn parse(s: &str) -> Result<Self> {
        let (a, p) = match s.split_once('/') {
            Some((a, p)) => (a, Some(p)),
            None => (s, None),
        };
        let addr: IpAddr = a.trim().parse().with_context(|| t!(cli.bad_ip, s = s))?;
        let max = if addr.is_ipv4() { 32 } else { 128 };
        let prefix = match p {
            Some(p) => p.trim().parse::<u8>().with_context(|| t!(cli.bad_mask, s = s))?,
            None => max,
        };
        ensure!(prefix <= max, t!(cli.bad_mask, s = s));
        Ok(Self { addr, prefix })
    }

    pub fn contains(&self, ip: IpAddr) -> bool {
        match (self.addr, ip.to_canonical()) {
            (IpAddr::V4(n), IpAddr::V4(i)) => {
                let m = u32::MAX.checked_shl(32 - self.prefix as u32).unwrap_or(0);
                u32::from(n) & m == u32::from(i) & m
            }
            (IpAddr::V6(n), IpAddr::V6(i)) => {
                let m = u128::MAX.checked_shl(128 - self.prefix as u32).unwrap_or(0);
                u128::from(n) & m == u128::from(i) & m
            }
            _ => false,
        }
    }
}

/// What the running server was started with.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Listen {
    pub(super) addr: SocketAddr,
    pub(super) public: Option<PublicUrl>,
    pub(super) proxies: Vec<IpNet>,
}

/// None: the server should not run (desktop, option off).
pub(super) fn wanted(app: &App) -> Option<Listen> {
    match &app.mode {
        Mode::Server(c) => Some(Listen {
            addr: c.listen,
            public: c.public_url.clone(),
            proxies: c.trusted_proxies.clone(),
        }),
        Mode::Desktop => {
            let w: WebSettings = app.settings().web;
            let ip: IpAddr = if w.lan { [0, 0, 0, 0].into() } else { [127, 0, 0, 1].into() };
            w.enabled.then(|| Listen {
                addr: SocketAddr::new(ip, w.port),
                public: None,
                proxies: Vec::new(),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_url() {
        let p = PublicUrl::parse("https://Likes.Example.com:443/path").unwrap();
        assert_eq!(
            (p.https, p.authority.as_str(), p.url.as_str()),
            (true, "likes.example.com", "https://likes.example.com")
        );
        assert_eq!(PublicUrl::parse("http://10.0.0.2:8080").unwrap().authority, "10.0.0.2:8080");
        assert!(PublicUrl::parse("likes.example.com").is_err());
        assert!(PublicUrl::parse("https://").is_err());
    }

    #[test]
    fn networks() {
        let n = IpNet::parse("172.16.0.0/12").unwrap();
        assert!(n.contains("172.20.1.2".parse().unwrap()));
        assert!(!n.contains("172.32.0.1".parse().unwrap()));
        assert!(IpNet::parse("::1").unwrap().contains("::1".parse().unwrap()));
        assert!(IpNet::parse("127.0.0.0/8").unwrap().contains("::ffff:127.0.0.1".parse().unwrap()));
        assert!(IpNet::parse("0.0.0.0/0").unwrap().contains("8.8.8.8".parse().unwrap()));
        assert!(IpNet::parse("10.0.0.0/33").is_err());
        assert!(IpNet::parse("nope").is_err());
    }
}
