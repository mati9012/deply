use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use deply_core::DomainName;
use reqwest::{Certificate, Client, header::HOST, redirect::Policy, tls::TlsInfo};
use time::OffsetDateTime;
use x509_parser::parse_x509_certificate;

use crate::PROBE_TIMEOUT;

const LETS_ENCRYPT: &str = "https://acme-v02.api.letsencrypt.org/directory";
const PROBE_HOSTNAME: &str = "certificate.deply.internal";

#[derive(Clone)]
pub struct PublicAccess {
    pub address: Ipv4Addr,
    pub bind: IpAddr,
    pub http_port: u16,
    pub https_port: u16,
    pub certificates: CertificateAuthority,
}

#[derive(Clone)]
pub struct CertificateAuthority {
    pub directory: String,
    pub directory_root: Option<String>,
    pub issuing_root: Option<Certificate>,
}

impl PublicAccess {
    #[must_use]
    pub fn new(address: Ipv4Addr) -> Self {
        Self {
            address,
            bind: Ipv4Addr::UNSPECIFIED.into(),
            http_port: 80,
            https_port: 443,
            certificates: CertificateAuthority {
                directory: LETS_ENCRYPT.to_owned(),
                directory_root: None,
                issuing_root: None,
            },
        }
    }

    pub(crate) async fn certificate_expiry(&self, hostname: &DomainName) -> Option<OffsetDateTime> {
        let local = SocketAddr::from((Ipv4Addr::LOCALHOST, self.https_port));
        let client = Client::builder()
            .redirect(Policy::none())
            .timeout(PROBE_TIMEOUT)
            .no_proxy()
            .resolve(hostname.as_str(), local)
            .tls_info(true)
            .tls_certs_merge(self.certificates.issuing_root.clone())
            .build()
            .ok()?;
        let response = client
            .head(format!("https://{hostname}:{}/", self.https_port))
            .header(HOST, PROBE_HOSTNAME)
            .send()
            .await
            .ok()?;
        let info = response.extensions().get::<TlsInfo>()?;
        let (_, certificate) = parse_x509_certificate(info.peer_certificate()?).ok()?;
        Some(certificate.validity().not_after.to_datetime())
    }
}
