use std::fs;
use std::io;

use jiff::ZonedDateTime;
use plist::{Data, Dictionary, Value};
use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, IsCa, Issuer, KeyPair, KeyUsagePurpose,
    PKCS_RSA_SHA256, PublicKeyData, RsaKeySize, SignatureAlgorithm, date_time_ymd,
};
use serde::Deserialize;

use super::message::{broken, dictionary};

const NEW_ID: &str = "/proc/sys/kernel/random/uuid";
const YEARS: i32 = 10;
const RSA_KEY: &str = "RSA PUBLIC KEY";
const PRIVATE: [&str; 2] = ["RootPrivateKey", "HostPrivateKey"];

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
pub(super) struct Record {
    #[serde(rename = "HostID")]
    pub(super) host_id: String,
    #[serde(rename = "SystemBUID")]
    pub(super) system_buid: String,
    pub(super) host_certificate: Data,
    pub(super) host_private_key: Data,
}

struct PhoneKey(Vec<u8>);

impl PhoneKey {
    fn from_pem(pem: &[u8]) -> io::Result<Self> {
        pem::parse(pem)
            .ok()
            .filter(|key| key.tag() == RSA_KEY)
            .map(|key| Self(key.into_contents()))
            .ok_or_else(|| broken("the phone sent a key of another kind"))
    }
}

impl PublicKeyData for PhoneKey {
    fn der_bytes(&self) -> &[u8] {
        &self.0
    }

    fn algorithm(&self) -> &'static SignatureAlgorithm {
        &PKCS_RSA_SHA256
    }
}

fn template(is_ca: IsCa, usages: Vec<KeyUsagePurpose>) -> CertificateParams {
    let today = ZonedDateTime::now();
    let in_year = |years| date_time_ymd(i32::from(today.year()) + years, 1, 1);
    let mut template = CertificateParams::default();
    template.distinguished_name = DistinguishedName::new();
    template.not_before = in_year(-1);
    template.not_after = in_year(YEARS);
    template.is_ca = is_ca;
    template.key_usages = usages;
    template
}

pub(super) fn create(phone_key: &[u8], system_buid: &str) -> io::Result<Dictionary> {
    let phone_key = PhoneKey::from_pem(phone_key)?;
    let new_key =
        || KeyPair::generate_rsa_for(&PKCS_RSA_SHA256, RsaKeySize::_2048).map_err(io::Error::other);
    let root = template(IsCa::Ca(BasicConstraints::Unconstrained), Vec::new());
    let leaf = template(
        IsCa::ExplicitNoCa,
        vec![
            KeyUsagePurpose::DigitalSignature,
            KeyUsagePurpose::KeyEncipherment,
        ],
    );
    let root_key = new_key()?;
    let host_key = new_key()?;
    let root_certificate = root.self_signed(&root_key).map_err(io::Error::other)?;
    let issuer = Issuer::from_params(&root, &root_key);
    let host_certificate = leaf.signed_by(&host_key, &issuer);
    let phone_certificate = leaf.signed_by(&phone_key, &issuer);
    let pem = |text: String| Value::Data(text.into_bytes());
    let host_id = fs::read_to_string(NEW_ID)?.trim().to_uppercase();
    Ok(dictionary([
        ("HostID", host_id.into()),
        ("SystemBUID", system_buid.into()),
        ("RootCertificate", pem(root_certificate.pem())),
        ("RootPrivateKey", pem(root_key.serialize_pem())),
        (
            "HostCertificate",
            pem(host_certificate.map_err(io::Error::other)?.pem()),
        ),
        ("HostPrivateKey", pem(host_key.serialize_pem())),
        (
            "DeviceCertificate",
            pem(phone_certificate.map_err(io::Error::other)?.pem()),
        ),
    ]))
}

pub(super) fn without_private_keys(record: &Dictionary) -> Dictionary {
    let mut shown = record.clone();
    for key in PRIVATE {
        shown.remove(key);
    }
    shown
}
