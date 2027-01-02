use std::io;
use std::os::unix::net::UnixStream;

use plist::{Dictionary, Value};

use crate::iphone::message::{broken, dictionary};
use crate::iphone::muxer::{receive, send};

use super::{Phone, Shared, UDID, files, lockdown};

const DONE: u32 = 0;
const MISSING: u32 = 2;
const REFUSED: u32 = 3;

type Service = fn(UnixStream, &Shared) -> io::Result<()>;

pub(super) fn attached(device: u32, udid: &str) -> Dictionary {
    let properties = dictionary([
        ("ConnectionType", "USB".into()),
        ("DeviceID", device.into()),
        ("SerialNumber", udid.into()),
    ]);
    dictionary([
        ("MessageType", "Attached".into()),
        ("DeviceID", device.into()),
        ("Properties", properties.into()),
    ])
}

pub(super) fn detached(device: u32) -> Dictionary {
    dictionary([
        ("MessageType", "Detached".into()),
        ("DeviceID", device.into()),
    ])
}

fn result(number: u32) -> Dictionary {
    dictionary([("MessageType", "Result".into()), ("Number", number.into())])
}

impl Phone {
    pub(super) fn tell(&mut self, event: &Dictionary) {
        self.listeners
            .retain_mut(|listener| send(listener, 0, event).is_ok());
    }

    fn devices(&self) -> Vec<Value> {
        let device = self.device.map(|device| attached(device, UDID));
        device.map(Value::from).into_iter().collect()
    }
}

pub(super) fn serve(mut client: UnixStream, shared: &Shared) -> io::Result<()> {
    loop {
        let (tag, request) = receive(&mut client)?;
        let text = |key: &str| request.get(key).and_then(Value::as_string);
        let id = text("PairRecordID").unwrap_or_default();
        let mut phone = shared.phone();
        let answer = match text("MessageType").unwrap_or_default() {
            "ListDevices" => dictionary([("DeviceList", phone.devices().into())]),
            "ReadBUID" => dictionary([("BUID", "30142955-444094379208051516".into())]),
            "ReadPairRecord" => match phone.records.get(id) {
                Some(record) => dictionary([("PairRecordData", Value::Data(record.clone()))]),
                None => result(MISSING),
            },
            "SavePairRecord" => {
                let record = request.get("PairRecordData").and_then(Value::as_data);
                let record = record.ok_or_else(|| broken("there is no record"))?;
                phone.records.insert(id.to_owned(), record.to_vec());
                result(DONE)
            }
            "Listen" => {
                send(&mut client, tag, &result(DONE))?;
                if let Some(device) = phone.device {
                    send(&mut client, 0, &attached(device, UDID))?;
                }
                phone.listeners.push(client.try_clone()?);
                continue;
            }
            "Connect" => {
                let number = |key: &str| request.get(key)?.as_unsigned_integer();
                let device = number("DeviceID").and_then(|device| u32::try_from(device).ok());
                let port = number("PortNumber").and_then(|port| u16::try_from(port).ok());
                let port = port.map(u16::from_be);
                let serve: Result<Service, _> = match port {
                    _ if phone.device.is_none() || device != phone.device => Err(MISSING),
                    Some(lockdown::PORT) => Ok(lockdown::serve),
                    Some(port) if phone.services.remove(&port) => Ok(files::serve),
                    _ => Err(REFUSED),
                };
                match serve {
                    Ok(serve) => {
                        phone.connections.push(client.try_clone()?);
                        drop(phone);
                        send(&mut client, tag, &result(DONE))?;
                        return serve(client, shared);
                    }
                    Err(number) => result(number),
                }
            }
            _ => result(1),
        };
        drop(phone);
        send(&mut client, tag, &answer)?;
    }
}
