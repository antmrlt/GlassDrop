//! Sonde matérielle : vérifie que Bluetooth LE et le Wi-Fi Direct marchent sur ce PC.
//! Chaque étape est indépendante : un échec n'empêche pas de tester la suivante.
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use windows::core::{Result, GUID, HSTRING};
use windows::Devices::Bluetooth::Advertisement::*;
use windows::Devices::Bluetooth::BluetoothAdapter;
use windows::Devices::Bluetooth::GenericAttributeProfile::*;
use windows::Devices::WiFiDirect::*;
use windows::Security::Credentials::PasswordCredential;
use windows::Storage::Streams::DataWriter;

fn step<T>(name: &str, f: impl FnOnce() -> Result<T>) -> Option<T> {
    match f() {
        Ok(v) => {
            println!("[ok]    {name}");
            Some(v)
        }
        Err(e) => {
            println!("[échec] {name} : {}", e.message());
            None
        }
    }
}

fn main() {
    step("adaptateur Bluetooth", || {
        let ad = BluetoothAdapter::GetDefaultAsync()?.get()?;
        let radio = ad.GetRadioAsync()?.get()?;
        println!(
            "        LE={} périphérique={} central={} étendue={} radio={:?}",
            ad.IsLowEnergySupported()?,
            ad.IsPeripheralRoleSupported()?,
            ad.IsCentralRoleSupported()?,
            ad.IsExtendedAdvertisingSupported().unwrap_or(false),
            radio.State()?
        );
        Ok(())
    });

    let publ = step("annonce BLE", || {
        let publ = BluetoothLEAdvertisementPublisher::new()?;
        let md = BluetoothLEManufacturerData::new()?;
        md.SetCompanyId(0xFFFF)?;
        let w = DataWriter::new()?;
        w.WriteBytes(&[0x47, 0x44, 1, 1, 1, 2, 3, 4])?;
        w.WriteBytes("Test PC".as_bytes())?;
        md.SetData(&w.DetachBuffer()?)?;
        publ.Advertisement()?.ManufacturerData()?.Append(&md)?;
        publ.Start()?;
        Ok(publ)
    });

    let count = Arc::new(AtomicUsize::new(0));
    let watcher = step("écoute BLE", || {
        let watcher = BluetoothLEAdvertisementWatcher::new()?;
        watcher.SetScanningMode(BluetoothLEScanningMode::Active)?;
        let c2 = count.clone();
        watcher.Received(&windows::Foundation::TypedEventHandler::new(move |_, _| {
            c2.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }))?;
        watcher.Start()?;
        Ok(watcher)
    });

    step("serveur GATT", || {
        let svc = GUID::from_u128(0x6f1d0001_5a1e_4c1a_9d2b_676c61737364);
        let r = GattServiceProvider::CreateAsync(svc)?.get()?;
        println!("        création : {:?}", r.Error()?);
        Ok(())
    });

    let wfd = step("réseau Wi-Fi Direct (legacy)", || {
        let p = WiFiDirectAdvertisementPublisher::new()?;
        let adv = p.Advertisement()?;
        adv.SetIsAutonomousGroupOwnerEnabled(true)?;
        let legacy = adv.LegacySettings()?;
        legacy.SetIsEnabled(true)?;
        legacy.SetSsid(&HSTRING::from("DIRECT-GD-sonde"))?;
        let cred = PasswordCredential::new()?;
        cred.SetPassword(&HSTRING::from("glassdrop-sonde"))?;
        legacy.SetPassphrase(&cred)?;
        p.Start()?;
        Ok(p)
    });

    std::thread::sleep(Duration::from_secs(5));
    if let Some(p) = &publ {
        println!("annonce BLE : {:?}", p.Status());
    }
    if let Some(w) = &watcher {
        println!("écoute BLE : {:?}, annonces reçues = {}", w.Status(), count.load(Ordering::Relaxed));
    }
    if let Some(p) = &wfd {
        println!("Wi-Fi Direct : {:?}", p.Status());
        let _ = std::process::Command::new("ipconfig").status();
        let _ = p.Stop();
    }
}
