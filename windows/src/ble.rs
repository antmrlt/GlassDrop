//! Bluetooth LE : annonce, détection des appareils proches, serveur et client GATT.

use crate::proto::{Device, Identity, Reply, Request};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows::core::GUID;
use windows::Devices::Bluetooth::Advertisement::*;
use windows::Devices::Bluetooth::GenericAttributeProfile::*;
use windows::Devices::Bluetooth::{BluetoothAddressType, BluetoothCacheMode, BluetoothLEDevice};
use windows::Foundation::TypedEventHandler;
use windows::Storage::Streams::{DataReader, DataWriter, IBuffer};

pub const SERVICE: GUID = GUID::from_u128(0x6f1d0001_5a1e_4c1a_9d2b_676c61737364);
pub const CH_REQUEST: GUID = GUID::from_u128(0x6f1d0002_5a1e_4c1a_9d2b_676c61737364);
pub const CH_REPLY: GUID = GUID::from_u128(0x6f1d0003_5a1e_4c1a_9d2b_676c61737364);
/// Lecture "id|type|nom" : permet de retrouver un appareil par son serveur GATT.
pub const CH_INFO: GUID = GUID::from_u128(0x6f1d0004_5a1e_4c1a_9d2b_676c61737364);
const COMPANY: u16 = 0xFFFF;

pub type Devices = Arc<Mutex<HashMap<String, Device>>>;
pub type OnRequest = Arc<dyn Fn(Request) -> Reply + Send + Sync>;

/// Serveurs GlassDrop connectables vus récemment : adresse -> (aléatoire, rssi, vu à).
fn gatt_candidates() -> &'static Mutex<HashMap<u64, (bool, i16, Instant)>> {
    static C: OnceLock<Mutex<HashMap<u64, (bool, i16, Instant)>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Réponses en attente, par appareil : seul celui qui a écrit la demande peut
/// lire la réponse (elle peut contenir le mot de passe du réseau temporaire).
fn replies() -> &'static Mutex<HashMap<String, (Vec<u8>, Instant)>> {
    static R: OnceLock<Mutex<HashMap<String, (Vec<u8>, Instant)>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(HashMap::new()))
}

const MAX_REQUEST: usize = 64 * 1024;

fn bytes_of(buf: &IBuffer) -> windows::core::Result<Vec<u8>> {
    let n = buf.Length()? as usize;
    let mut v = vec![0u8; n];
    if n > 0 {
        DataReader::FromBuffer(buf)?.ReadBytes(&mut v)?;
    }
    Ok(v)
}

fn buffer_of(b: &[u8]) -> windows::core::Result<IBuffer> {
    let w = DataWriter::new()?;
    w.WriteBytes(b)?;
    w.DetachBuffer()
}

/// Garde vivants les objets Bluetooth tant que l'app tourne.
pub struct Ble {
    _publisher: BluetoothLEAdvertisementPublisher,
    _watcher: BluetoothLEAdvertisementWatcher,
    _provider: GattServiceProvider,
}

pub fn advertisement_payload(ident: &Identity, kind: u8) -> Vec<u8> {
    let mut p = vec![0x47, 0x44, 2, kind];
    p.extend_from_slice(&ident.id_bytes());
    let mut name = String::new();
    for c in ident.name.chars() {
        if name.len() + c.len_utf8() > 14 {
            break;
        }
        name.push(c);
    }
    p.extend_from_slice(name.as_bytes());
    p
}

pub fn parse_payload(d: &[u8]) -> Option<(u8, String, String)> {
    if d.len() < 8 || d[0] != 0x47 || d[1] != 0x44 || d[2] < 2 {
        return None;
    }
    let id = d[4..8].iter().map(|b| format!("{b:02x}")).collect::<String>();
    let name = String::from_utf8_lossy(&d[8..]).to_string();
    Some((d[3], id, name))
}

pub fn start(ident: &Identity, devices: Devices, on_request: OnRequest) -> windows::core::Result<Ble> {
    // 1. Annonce "je suis là" avec notre nom.
    let publisher = BluetoothLEAdvertisementPublisher::new()?;
    let md = BluetoothLEManufacturerData::new()?;
    md.SetCompanyId(COMPANY)?;
    md.SetData(&buffer_of(&advertisement_payload(ident, crate::proto::KIND_PC))?)?;
    publisher.Advertisement()?.ManufacturerData()?.Append(&md)?;
    publisher.Start()?;

    // 2. Écoute des autres appareils GlassDrop.
    let watcher = BluetoothLEAdvertisementWatcher::new()?;
    watcher.SetScanningMode(BluetoothLEScanningMode::Active)?;
    let my_id = ident.id.clone();
    watcher.Received(&TypedEventHandler::new(move |_, args: &Option<BluetoothLEAdvertisementReceivedEventArgs>| {
        let Some(a) = args else { return Ok(()) };
        let random = a.BluetoothAddressType().map(|t| t == BluetoothAddressType::Random).unwrap_or(false);
        if a.IsConnectable().unwrap_or(false) {
            let uuids = a.Advertisement()?.ServiceUuids()?;
            let mut has = false;
            for i in 0..uuids.Size()? {
                if uuids.GetAt(i)? == SERVICE {
                    has = true;
                }
            }
            if has {
                gatt_candidates().lock().unwrap().insert(a.BluetoothAddress()?, (random, a.RawSignalStrengthInDBm()?, Instant::now()));
            }
        }
        let list = a.Advertisement()?.ManufacturerData()?;
        for i in 0..list.Size()? {
            let md = list.GetAt(i)?;
            if md.CompanyId()? != COMPANY {
                continue;
            }
            let data = bytes_of(&md.Data()?)?;
            if let Some((kind, id, name)) = parse_payload(&data) {
                if id == my_id {
                    continue;
                }
                let mut map = devices.lock().unwrap();
                let e = map.entry(id.clone()).or_insert(Device {
                    id,
                    name: name.clone(),
                    kind,
                    ble: None,
                    ble_random: random,
                    lan: None,
                    rssi: -100,
                    seen: Instant::now(),
                });
                e.ble = Some(a.BluetoothAddress()?);
                e.ble_random = random;
                e.rssi = a.RawSignalStrengthInDBm()?;
                e.seen = Instant::now();
                if !name.is_empty() {
                    e.name = name;
                }
            }
        }
        Ok(())
    }))?;
    watcher.Start()?;

    // 3. Serveur GATT : DEMANDE (écriture par morceaux) et RÉPONSE (lecture).
    let res = GattServiceProvider::CreateAsync(SERVICE)?.get()?;
    let provider = res.ServiceProvider()?;
    let service = provider.Service()?;

    let wp = GattLocalCharacteristicParameters::new()?;
    wp.SetCharacteristicProperties(GattCharacteristicProperties::Write | GattCharacteristicProperties::WriteWithoutResponse)?;
    wp.SetWriteProtectionLevel(GattProtectionLevel::Plain)?;
    let req_ch = service.CreateCharacteristicAsync(CH_REQUEST, &wp)?.get()?.Characteristic()?;
    let partial: Arc<Mutex<HashMap<String, Vec<u8>>>> = Arc::new(Mutex::new(HashMap::new()));
    req_ch.WriteRequested(&TypedEventHandler::new(move |_, args: &Option<GattWriteRequestedEventArgs>| {
        let Some(args) = args else { return Ok(()) };
        let deferral = args.GetDeferral()?;
        let req = args.GetRequestAsync()?.get()?;
        let chunk = bytes_of(&req.Value()?)?;
        let peer = args.Session()?.DeviceId()?.Id()?.to_string();
        if req.Option()? == GattWriteOption::WriteWithResponse {
            req.Respond()?;
        }
        deferral.Complete()?;
        if let Some((&flags, body)) = chunk.split_first() {
            let mut parts = partial.lock().unwrap();
            if flags & 1 != 0 {
                parts.insert(peer.clone(), Vec::new());
            }
            let buf = parts.entry(peer.clone()).or_default();
            buf.extend_from_slice(body);
            if buf.len() > MAX_REQUEST || parts.len() > 16 {
                // Demande trop grande ou trop d'appareils en parallèle : on jette.
                parts.remove(&peer);
                return Ok(());
            }
            if flags & 2 != 0 {
                let full = parts.remove(&peer).unwrap_or_default();
                drop(parts);
                if let Ok(r) = serde_json::from_slice::<Request>(&full) {
                    let cb = on_request.clone();
                    std::thread::spawn(move || {
                        let rep = cb(r);
                        let mut all = replies().lock().unwrap();
                        all.retain(|_, v| v.1.elapsed() < Duration::from_secs(120));
                        all.insert(peer, (serde_json::to_vec(&rep).unwrap_or_default(), Instant::now()));
                    });
                }
            }
        }
        Ok(())
    }))?;

    let rp = GattLocalCharacteristicParameters::new()?;
    rp.SetCharacteristicProperties(GattCharacteristicProperties::Read)?;
    rp.SetReadProtectionLevel(GattProtectionLevel::Plain)?;
    let reply_ch = service.CreateCharacteristicAsync(CH_REPLY, &rp)?.get()?.Characteristic()?;
    reply_ch.ReadRequested(&TypedEventHandler::new(move |_, args: &Option<GattReadRequestedEventArgs>| {
        let Some(args) = args else { return Ok(()) };
        let deferral = args.GetDeferral()?;
        let req = args.GetRequestAsync()?.get()?;
        let off = req.Offset()? as usize;
        let peer = args.Session()?.DeviceId()?.Id()?.to_string();
        let data = replies().lock().unwrap().get(&peer).map(|v| v.0.clone()).unwrap_or_default();
        let slice = if off < data.len() { &data[off..] } else { &[][..] };
        req.RespondWithValue(&buffer_of(slice)?)?;
        deferral.Complete()?;
        Ok(())
    }))?;

    let ip = GattLocalCharacteristicParameters::new()?;
    ip.SetCharacteristicProperties(GattCharacteristicProperties::Read)?;
    ip.SetReadProtectionLevel(GattProtectionLevel::Plain)?;
    let info = format!("{}|{}|{}", ident.id, crate::proto::KIND_PC, ident.name).into_bytes();
    let info_ch = service.CreateCharacteristicAsync(CH_INFO, &ip)?.get()?.Characteristic()?;
    info_ch.ReadRequested(&TypedEventHandler::new(move |_, args: &Option<GattReadRequestedEventArgs>| {
        let Some(args) = args else { return Ok(()) };
        let deferral = args.GetDeferral()?;
        let req = args.GetRequestAsync()?.get()?;
        let off = (req.Offset()? as usize).min(info.len());
        req.RespondWithValue(&buffer_of(&info[off..])?)?;
        deferral.Complete()?;
        Ok(())
    }))?;

    let ap = GattServiceProviderAdvertisingParameters::new()?;
    ap.SetIsConnectable(true)?;
    ap.SetIsDiscoverable(true)?;
    provider.StartAdvertisingWithParameters(&ap)?;

    Ok(Ble { _publisher: publisher, _watcher: watcher, _provider: provider })
}

struct Link {
    dev: BluetoothLEDevice,
    session: GattSession,
    svc: GattDeviceService,
}

fn open_link(addr: u64, random: bool) -> Result<Link, String> {
    let fail = |e: windows::core::Error| format!("Bluetooth : {}", e.message());
    let kind = if random { BluetoothAddressType::Random } else { BluetoothAddressType::Public };
    let dev = BluetoothLEDevice::FromBluetoothAddressWithBluetoothAddressTypeAsync(addr, kind).and_then(|a| a.get()).map_err(fail)?;
    let session = GattSession::FromDeviceIdAsync(&dev.BluetoothDeviceId().map_err(fail)?).and_then(|a| a.get()).map_err(fail)?;
    let _ = session.SetMaintainConnection(true);
    let services = dev.GetGattServicesForUuidWithCacheModeAsync(SERVICE, BluetoothCacheMode::Uncached).and_then(|a| a.get()).map_err(fail)?;
    if services.Status().map_err(fail)? != GattCommunicationStatus::Success || services.Services().map_err(fail)?.Size().unwrap_or(0) == 0 {
        let _ = dev.Close();
        return Err("appareil injoignable en Bluetooth".into());
    }
    let svc = services.Services().map_err(fail)?.GetAt(0).map_err(fail)?;
    Ok(Link { dev, session, svc })
}

fn characteristic(svc: &GattDeviceService, u: GUID) -> Result<GattCharacteristic, String> {
    let r = svc
        .GetCharacteristicsForUuidWithCacheModeAsync(u, BluetoothCacheMode::Uncached)
        .and_then(|a| a.get())
        .map_err(|e| format!("Bluetooth : {}", e.message()))?;
    r.Characteristics().and_then(|c| c.GetAt(0)).map_err(|_| "service GlassDrop incomplet".to_string())
}

fn read_value(ch: &GattCharacteristic) -> Option<Vec<u8>> {
    let r = ch.ReadValueWithCacheModeAsync(BluetoothCacheMode::Uncached).and_then(|a| a.get()).ok()?;
    if r.Status().ok()? != GattCommunicationStatus::Success {
        return None;
    }
    r.Value().and_then(|b| bytes_of(&b)).ok()
}

/// Ouvre une connexion GATT vers l'appareil : son adresse d'annonce d'abord,
/// sinon les serveurs GlassDrop proches dont l'INFO porte son identifiant.
fn open_for(target: &Device) -> Result<Link, String> {
    let mut last = "appareil hors de portée".to_string();
    if let Some(a) = target.ble {
        match open_link(a, target.ble_random) {
            Ok(l) => return Ok(l),
            Err(e) => last = e,
        }
    }
    let mut cands: Vec<(u64, bool, i16)> = gatt_candidates()
        .lock()
        .unwrap()
        .iter()
        .filter(|(a, v)| v.2.elapsed() < Duration::from_secs(30) && Some(**a) != target.ble)
        .map(|(a, v)| (*a, v.0, v.1))
        .collect();
    cands.sort_by_key(|c| -c.2);
    for (a, random, _) in cands.into_iter().take(4) {
        if let Ok(l) = open_link(a, random) {
            let id = characteristic(&l.svc, CH_INFO).ok().and_then(|c| read_value(&c)).map(|v| String::from_utf8_lossy(&v).split('|').next().unwrap_or("").to_string());
            if id.as_deref() == Some(target.id.as_str()) {
                return Ok(l);
            }
            let _ = l.dev.Close();
        }
    }
    Err(last)
}

/// Envoie une demande à un appareil et attend sa décision (lecture répétée de RÉPONSE).
pub fn send_request(target: &Device, req: &Request, timeout: Duration) -> Result<Reply, String> {
    let fail = |e: windows::core::Error| format!("Bluetooth : {}", e.message());
    let Link { dev, session, svc } = open_for(target)?;
    let ch = |u: GUID| characteristic(&svc, u);
    let req_ch = ch(CH_REQUEST)?;
    let reply_ch = ch(CH_REPLY)?;

    let body = serde_json::to_vec(req).map_err(|e| e.to_string())?;
    let mtu = session.MaxPduSize().unwrap_or(23) as usize;
    let chunk = mtu.saturating_sub(4).clamp(16, 500);
    let parts: Vec<&[u8]> = body.chunks(chunk).collect();
    for (i, p) in parts.iter().enumerate() {
        let mut v = vec![(if i == 0 { 1 } else { 0 }) | (if i == parts.len() - 1 { 2 } else { 0 })];
        v.extend_from_slice(p);
        let st = req_ch
            .WriteValueWithResultAndOptionAsync(&buffer_of(&v).map_err(fail)?, GattWriteOption::WriteWithResponse)
            .and_then(|a| a.get())
            .and_then(|r| r.Status())
            .map_err(fail)?;
        if st != GattCommunicationStatus::Success {
            return Err("envoi de la demande impossible".into());
        }
    }

    let start = Instant::now();
    while start.elapsed() < timeout {
        std::thread::sleep(Duration::from_millis(500));
        if let Some(bytes) = read_value(&reply_ch) {
            if let Ok(rep) = serde_json::from_slice::<Reply>(&bytes) {
                if rep.token == req.token {
                    let _ = dev.Close();
                    return Ok(rep);
                }
            }
        }
    }
    let _ = dev.Close();
    Err("pas de réponse".into())
}
