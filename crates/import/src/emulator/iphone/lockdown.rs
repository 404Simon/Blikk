use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::Arc;

use plist::{Dictionary, Value};
use rustls::client::danger::HandshakeSignatureValid;
use rustls::crypto::{CryptoProvider, aws_lc_rs, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{
    CertificateError, DigitallySignedStruct, DistinguishedName, ServerConfig, ServerConnection,
    SignatureScheme, StreamOwned,
};

use crate::iphone::message::{self, broken, dictionary};

use super::{NAME, Shared, Trust, UDID};

pub(super) const PORT: u16 = 62078;
const CERTIFICATES: [&str; 3] = ["HostCertificate", "RootCertificate", "DeviceCertificate"];
const PRIVATE_KEYS: [&str; 2] = ["HostPrivateKey", "RootPrivateKey"];
const PUBLIC_KEY: &str = "-----BEGIN RSA PUBLIC KEY-----
MIIBCgKCAQEAoS7l/ymA2zlE26Wdafo5ewZ2uVogCh/4SzP8QerezoCRbbKmDU6H
lr1RDAq5dsIn0N/v0e0CbIKJkrytNRHlqOFRzVxG5nhLzgDFVIVdAsmQmBRWu1kV
bwK4ZI21nNnrP2Gx2WafBpuxum6iVi1hZmF6WF7dudU0JqhDZBdw6SV/t8sR2Yrv
h2uacjFP6jz5IfVKAJw6tbmnWVOLbN0Fs/wWJrrFYyEDsm11l179PruqEIrRPYPY
4//xjHprToAIpr//FyF+8GuPLHg2G7+BisZxQJPkIvpVtgs4lHeoujRFc+20H7ti
2YCGH9YeeZEUI8Dep0EeRe4HHgQ0cmboFQIDAQAB
-----END RSA PUBLIC KEY-----
";

type Answer = Result<Dictionary, &'static str>;

pub(super) fn serve(mut socket: UnixStream, shared: &Shared) -> io::Result<()> {
    loop {
        if answer(&mut socket, shared, false)? == "StartSession" {
            let mut session = secure(socket, shared)?;
            while answer(&mut session, shared, true)? != "StopSession" {}
            return Ok(());
        }
    }
}

fn answer(
    channel: &mut (impl Read + Write),
    shared: &Shared,
    is_secure: bool,
) -> io::Result<String> {
    let request = message::receive(channel)?;
    let name = request.get("Request").and_then(Value::as_string);
    let name = name.unwrap_or_default().to_owned();
    let (mut answer, done) = match shared.obey(&name, &request, is_secure) {
        Ok(answer) => (answer, name.clone()),
        Err(error) => (dictionary([("Error", error.into())]), String::new()),
    };
    answer.insert("Request".to_owned(), name.into());
    message::send(channel, &answer)?;
    Ok(done)
}

impl Shared {
    fn obey(&self, name: &str, request: &Dictionary, is_secure: bool) -> Answer {
        let text = |key: &str| request.get(key).and_then(Value::as_string);
        let mut phone = self.phone();
        match name {
            "QueryType" => Ok(dictionary([("Type", "com.apple.mobile.lockdown".into())])),
            "GetValue" => value(text("Key")).map(|value| dictionary([("Value", value)])),
            "Pair" if phone.is_locked => Err("PasswordProtected"),
            "Pair" => match phone.trust {
                Trust::Asked => Err("PairingDialogResponsePending"),
                Trust::Denied => Err("UserDeniedPairing"),
                Trust::Given => {
                    let (host, certificates) = host(request).ok_or("InvalidPairRecord")?;
                    phone.hosts.insert(host, certificates);
                    Ok(dictionary([("EscrowBag", Value::Data(vec![7; 32]))]))
                }
            },
            "ValidatePair" => {
                let (host, _) = host(request).ok_or("InvalidPairRecord")?;
                let is_known = phone.hosts.contains_key(&host);
                is_known.then(Dictionary::new).ok_or("InvalidHostID")
            }
            "StartSession" if !phone.hosts.contains_key(text("HostID").unwrap_or_default()) => {
                Err("InvalidHostID")
            }
            "StartSession" | "StartService" if phone.is_locked => Err("PasswordProtected"),
            "StartSession" => Ok(dictionary([
                ("SessionID", "1".into()),
                ("EnableSessionSSL", true.into()),
            ])),
            "StopSession" => Ok(Dictionary::new()),
            "StartService" if !is_secure => Err("SessionInactive"),
            "StartService" if text("Service") == Some("com.apple.afc") => {
                let port = phone.last_service.checked_add(1).ok_or("ServiceLimit")?;
                phone.last_service = port;
                phone.services.insert(port);
                Ok(dictionary([
                    ("Port", port.into()),
                    ("EnableServiceSSL", true.into()),
                ]))
            }
            "StartService" => Err("InvalidService"),
            _ => Err("UnknownRequest"),
        }
    }
}

fn value(key: Option<&str>) -> Result<Value, &'static str> {
    let values = dictionary([
        ("DeviceClass", "iPhone".into()),
        ("DeviceName", NAME.into()),
        ("DevicePublicKey", Value::Data(PUBLIC_KEY.into())),
        ("ProductVersion", "18.1".into()),
        ("UniqueDeviceID", UDID.into()),
        ("WiFiAddress", "02:00:00:00:00:01".into()),
    ]);
    match key {
        Some(key) => values.get(key).cloned().ok_or("MissingValue"),
        None => Ok(values.into()),
    }
}

fn host(request: &Dictionary) -> Option<(String, Vec<CertificateDer<'static>>)> {
    let record = request.get("PairRecord")?.as_dictionary()?;
    if PRIVATE_KEYS.iter().any(|key| record.contains_key(key)) {
        return None;
    }
    let host = record.get("HostID")?.as_string()?.to_owned();
    let certificates = CERTIFICATES.into_iter().map(|key| {
        let certificate = record.get(key)?.as_data()?;
        CertificateDer::from_pem_slice(certificate).ok()
    });
    Some((host, certificates.collect::<Option<_>>()?))
}

pub(super) fn secure(
    socket: UnixStream,
    shared: &Shared,
) -> io::Result<StreamOwned<ServerConnection, UnixStream>> {
    let provider = Arc::new(aws_lc_rs::default_provider());
    let hosts = OnlyHosts {
        certificates: shared.phone().hosts.values().flatten().cloned().collect(),
        provider: Arc::clone(&provider),
    };
    let identity = rcgen::generate_simple_self_signed(Vec::new()).map_err(io::Error::other)?;
    let key = PrivateKeyDer::try_from(identity.signing_key.serialize_der()).map_err(broken)?;
    let config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(io::Error::other)?
        .with_client_cert_verifier(Arc::new(hosts))
        .with_single_cert(vec![identity.cert.into()], key)
        .map_err(io::Error::other)?;
    let connection = ServerConnection::new(Arc::new(config)).map_err(io::Error::other)?;
    Ok(StreamOwned::new(connection, socket))
}

#[derive(Debug)]
struct OnlyHosts {
    certificates: Vec<CertificateDer<'static>>,
    provider: Arc<CryptoProvider>,
}

impl ClientCertVerifier for OnlyHosts {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        certificate: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, rustls::Error> {
        if self.certificates.contains(certificate) {
            Ok(ClientCertVerified::assertion())
        } else {
            Err(CertificateError::UnknownIssuer.into())
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let algorithms = &self.provider.signature_verification_algorithms;
        verify_tls12_signature(message, certificate, signature, algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let algorithms = &self.provider.signature_verification_algorithms;
        verify_tls13_signature(message, certificate, signature, algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}
