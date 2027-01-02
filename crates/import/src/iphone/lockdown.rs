use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;

use plist::{Dictionary, Value};

use super::channel::Channel;
use super::message::{self, broken, dictionary};
use super::muxer::Muxer;
use super::record::{self, Record};

const PORT: u16 = 62078;
const LABEL: &str = "Blikk";
const ESCROW_BAG: &str = "EscrowBag";

pub(super) enum Refusal {
    NotPaired,
    Locked,
    Undecided,
    Denied,
    Other(String),
    Failed(io::Error),
}

impl From<io::Error> for Refusal {
    fn from(error: io::Error) -> Self {
        match error.get_ref() {
            Some(cause) if cause.is::<rustls::Error>() => Self::NotPaired,
            _ => Self::Failed(error),
        }
    }
}

impl From<&str> for Refusal {
    fn from(error: &str) -> Self {
        match error {
            "InvalidHostID" | "MissingHostID" | "InvalidPairRecord" | "MissingPairRecord" => {
                Self::NotPaired
            }
            "PasswordProtected" | "DeviceLocked" | "EscrowLocked" => Self::Locked,
            "PairingDialogResponsePending" => Self::Undecided,
            "UserDeniedPairing" => Self::Denied,
            other => Self::Other(other.to_owned()),
        }
    }
}

type Result<T> = std::result::Result<T, Refusal>;

pub(super) struct Lockdown(UnixStream);

impl Lockdown {
    pub(super) fn connect(muxer: &Muxer, device: u32) -> io::Result<Self> {
        Ok(Self(muxer.connect(device, PORT)?))
    }

    pub(super) fn value(&mut self, key: &str) -> Result<Value> {
        let request = dictionary([("Key", key.into())]);
        let mut answer = ask(&mut self.0, "GetValue", request)?;
        let value = answer.remove("Value");
        Ok(value.ok_or_else(|| broken("the phone answered without the value"))?)
    }

    pub(super) fn name(&mut self) -> Option<String> {
        let name = self.value("DeviceName").ok()?.into_string()?;
        Some(name).filter(|name| !name.trim().is_empty())
    }

    pub(super) fn new_record(&mut self, system_buid: &str) -> Result<Dictionary> {
        let key = self.value("DevicePublicKey")?;
        let key = key
            .as_data()
            .ok_or_else(|| broken("the phone sent a key that is not readable"))?;
        let mut record = record::create(key, system_buid)?;
        if let Ok(address) = self.value("WiFiAddress") {
            record.insert("WiFiMACAddress".to_owned(), address);
        }
        Ok(record)
    }

    pub(super) fn pair(&mut self, record: &mut Dictionary) -> Result<()> {
        let options = dictionary([("ExtendedPairingErrors", true.into())]);
        let request = dictionary([
            ("PairRecord", record::without_private_keys(record).into()),
            ("PairingOptions", options.into()),
            ("ProtocolVersion", "2".into()),
        ]);
        let mut answer = ask(&mut self.0, "Pair", request)?;
        if let Some(bag) = answer.remove(ESCROW_BAG) {
            record.insert(ESCROW_BAG.to_owned(), bag);
        }
        Ok(())
    }

    pub(super) fn start_session(mut self, record: &Record) -> Result<Session> {
        let request = dictionary([
            ("HostID", record.host_id.as_str().into()),
            ("SystemBUID", record.system_buid.as_str().into()),
        ]);
        let answer = ask(&mut self.0, "StartSession", request)?;
        let is_secure = is_set(&answer, "EnableSessionSSL");
        Ok(Session(channel(self.0, is_secure, record)?))
    }
}

pub(super) struct Session(Channel);

impl Session {
    pub(super) fn open_service(
        &mut self,
        name: &str,
        (muxer, device): (&Muxer, u32),
        record: &Record,
    ) -> Result<Channel> {
        let request = dictionary([("Service", name.into())]);
        let answer = ask(&mut self.0, "StartService", request)?;
        let port = answer.get("Port").and_then(Value::as_unsigned_integer);
        let port = port.and_then(|port| u16::try_from(port).ok());
        let port = port.ok_or_else(|| broken("the phone started a service without a port"))?;
        let socket = muxer.connect(device, port)?;
        let is_secure = is_set(&answer, "EnableServiceSSL");
        Ok(channel(socket, is_secure, record)?)
    }
}

fn channel(socket: UnixStream, is_secure: bool, record: &Record) -> io::Result<Channel> {
    if is_secure {
        Channel::secure(socket, record)
    } else {
        Ok(Channel::Plain(socket))
    }
}

fn is_set(answer: &Dictionary, key: &str) -> bool {
    answer.get(key).and_then(Value::as_boolean) == Some(true)
}

fn ask(
    channel: &mut (impl Read + Write),
    request: &str,
    mut message: Dictionary,
) -> Result<Dictionary> {
    message.insert("Label".to_owned(), LABEL.into());
    message.insert("Request".to_owned(), request.into());
    message::send(channel, &message)?;
    let answer = message::receive(channel)?;
    match answer.get("Error") {
        None => Ok(answer),
        Some(error) => Err(error.as_string().unwrap_or("UnknownError").into()),
    }
}
