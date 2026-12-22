//! Allume la radio Bluetooth (comme le bouton des Paramètres rapides).
use windows::Devices::Bluetooth::BluetoothAdapter;
use windows::Devices::Radios::{Radio, RadioAccessStatus, RadioState};

fn main() -> windows::core::Result<()> {
    let access = Radio::RequestAccessAsync()?.get()?;
    if access != RadioAccessStatus::Allowed {
        println!("Accès à la radio refusé : {access:?}");
        return Ok(());
    }
    let ad = BluetoothAdapter::GetDefaultAsync()?.get()?;
    let radio = ad.GetRadioAsync()?.get()?;
    println!("Avant : {:?}", radio.State()?);
    let r = radio.SetStateAsync(RadioState::On)?.get()?;
    std::thread::sleep(std::time::Duration::from_secs(2));
    println!("Résultat : {r:?}, après : {:?}", radio.State()?);
    Ok(())
}
