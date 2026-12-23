//! Réseau temporaire : création (Wi-Fi Direct "legacy") et connexion (API WLAN).

use crate::proto::{HostInfo, Identity, PORT};
use std::time::{Duration, Instant};
use windows::core::{HSTRING, PCWSTR};
use windows::Devices::WiFiDirect::*;
use windows::Security::Credentials::PasswordCredential;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::NetworkManagement::WiFi::*;

/// Adresse du PC sur son propre réseau Wi-Fi Direct (constatée sur Windows 11).
pub const HOST_IP: &str = "192.168.137.1";

pub struct Hotspot {
    publisher: WiFiDirectAdvertisementPublisher,
    pub info: HostInfo,
}

impl Drop for Hotspot {
    fn drop(&mut self) {
        let _ = self.publisher.Stop();
    }
}

/// Démarre le réseau temporaire. Le PC reste connecté à sa box en parallèle.
/// Le mot de passe (128 bits) est neuf à chaque transfert.
pub fn host(ident: &Identity) -> Result<Hotspot, String> {
    let pass = crate::proto::random_hex(16);
    let fail = |e: windows::core::Error| format!("Wi-Fi Direct : {}", e.message());
    let p = WiFiDirectAdvertisementPublisher::new().map_err(fail)?;
    let adv = p.Advertisement().map_err(fail)?;
    adv.SetIsAutonomousGroupOwnerEnabled(true).map_err(fail)?;
    let legacy = adv.LegacySettings().map_err(fail)?;
    legacy.SetIsEnabled(true).map_err(fail)?;
    legacy.SetSsid(&HSTRING::from(ident.ssid())).map_err(fail)?;
    let cred = PasswordCredential::new().map_err(fail)?;
    cred.SetPassword(&HSTRING::from(pass.as_str())).map_err(fail)?;
    legacy.SetPassphrase(&cred).map_err(fail)?;
    p.Start().map_err(fail)?;
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(4) {
        match p.Status() {
            Ok(WiFiDirectAdvertisementPublisherStatus::Started) => {
                return Ok(Hotspot {
                    publisher: p,
                    info: HostInfo { ssid: ident.ssid(), pass: pass.clone(), ip: HOST_IP.into(), port: PORT },
                })
            }
            Ok(WiFiDirectAdvertisementPublisherStatus::Aborted) => return Err("le Wi-Fi Direct a refusé de démarrer".into()),
            _ => std::thread::sleep(Duration::from_millis(100)),
        }
    }
    Err("le Wi-Fi Direct ne démarre pas".into())
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Connexion temporaire à un autre réseau ; à la fin, retour au Wi-Fi habituel.
pub struct Joined {
    handle: HANDLE,
    iface: windows::core::GUID,
    temp_profile: Vec<u16>,
    previous: Option<Vec<u16>>,
}

impl Drop for Joined {
    fn drop(&mut self) {
        unsafe {
            WlanDisconnect(self.handle, &self.iface, None);
            WlanDeleteProfile(self.handle, &self.iface, PCWSTR(self.temp_profile.as_ptr()), None);
            if let Some(prev) = &self.previous {
                let params = WLAN_CONNECTION_PARAMETERS {
                    wlanConnectionMode: wlan_connection_mode_profile,
                    strProfile: PCWSTR(prev.as_ptr()),
                    pDot11Ssid: std::ptr::null_mut(),
                    pDesiredBssidList: std::ptr::null_mut(),
                    dot11BssType: dot11_BSS_type_infrastructure,
                    dwFlags: 0,
                };
                WlanConnect(self.handle, &self.iface, &params, None);
            }
            WlanCloseHandle(self.handle, None);
        }
    }
}

/// Rejoint le réseau GlassDrop d'un autre PC.
pub fn join(h: &HostInfo) -> Result<Joined, String> {
    // Jamais un autre réseau qu'un réseau GlassDrop (protège les profils Wi-Fi existants).
    h.validate().map_err(|e| e.to_string())?;
    unsafe { join_inner(h, false) }
}

/// Rejoint le point d'accès créé par un téléphone (son SSID est choisi par
/// Android). On refuse un nom déjà connu de Windows : le profil temporaire
/// ne doit jamais remplacer un réseau enregistré.
pub fn join_peer(h: &HostInfo) -> Result<Joined, String> {
    h.validate_peer().map_err(|e| e.to_string())?;
    unsafe { join_inner(h, true) }
}

unsafe fn join_inner(h: &HostInfo, check_known: bool) -> Result<Joined, String> {
    {
        let mut ver = 0u32;
        let mut handle = HANDLE::default();
        if WlanOpenHandle(2, None, &mut ver, &mut handle) != 0 {
            return Err("Wi-Fi indisponible".into());
        }
        let mut list: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
        if WlanEnumInterfaces(handle, None, &mut list) != 0 || list.is_null() || (*list).dwNumberOfItems == 0 {
            WlanCloseHandle(handle, None);
            return Err("aucune carte Wi-Fi".into());
        }
        let iface = (*list).InterfaceInfo[0].InterfaceGuid;
        WlanFreeMemory(list as *const _);

        // Mémorise le réseau actuel pour s'y reconnecter ensuite.
        let mut previous = None;
        let mut size = 0u32;
        let mut data: *mut core::ffi::c_void = std::ptr::null_mut();
        if WlanQueryInterface(handle, &iface, wlan_intf_opcode_current_connection, None, &mut size, &mut data, None) == 0 && !data.is_null() {
            let attr = &*(data as *const WLAN_CONNECTION_ATTRIBUTES);
            let n = attr.strProfileName.iter().position(|&c| c == 0).unwrap_or(0);
            if n > 0 {
                let mut v = attr.strProfileName[..n].to_vec();
                v.push(0);
                previous = Some(v);
            }
            WlanFreeMemory(data as *const _);
        }

        if check_known {
            let name = wide(&h.ssid);
            let mut xml = windows::core::PWSTR::null();
            if WlanGetProfile(handle, &iface, PCWSTR(name.as_ptr()), None, &mut xml, None, None) == 0 {
                if !xml.is_null() {
                    WlanFreeMemory(xml.0 as *const _);
                }
                WlanCloseHandle(handle, None);
                return Err("ce réseau Wi-Fi est déjà enregistré sur le PC".into());
            }
        }
        let ssid = xml_escape(&h.ssid);
        let xml = format!(
            r#"<?xml version="1.0"?><WLANProfile xmlns="http://www.microsoft.com/networking/WLAN/profile/v1"><name>{ssid}</name><SSIDConfig><SSID><name>{ssid}</name></SSID></SSIDConfig><connectionType>ESS</connectionType><connectionMode>manual</connectionMode><MSM><security><authEncryption><authentication>WPA2PSK</authentication><encryption>AES</encryption><useOneX>false</useOneX></authEncryption><sharedKey><keyType>passPhrase</keyType><protected>false</protected><keyMaterial>{}</keyMaterial></sharedKey></security></MSM></WLANProfile>"#,
            xml_escape(&h.pass)
        );
        let xmlw = wide(&xml);
        let mut reason = 0u32;
        if WlanSetProfile(handle, &iface, 0, PCWSTR(xmlw.as_ptr()), PCWSTR::null(), true, None, &mut reason) != 0 {
            WlanCloseHandle(handle, None);
            return Err(format!("profil Wi-Fi refusé ({reason})"));
        }
        let name = wide(&h.ssid);
        let params = WLAN_CONNECTION_PARAMETERS {
            wlanConnectionMode: wlan_connection_mode_profile,
            strProfile: PCWSTR(name.as_ptr()),
            pDot11Ssid: std::ptr::null_mut(),
            pDesiredBssidList: std::ptr::null_mut(),
            dot11BssType: dot11_BSS_type_infrastructure,
            dwFlags: 0,
        };
        let joined = Joined { handle, iface, temp_profile: name.clone(), previous };
        if WlanConnect(handle, &iface, &params, None) != 0 {
            return Err("connexion au réseau temporaire impossible".into());
        }
        // Attend que l'hôte réponde sur le réseau temporaire.
        let addr: std::net::SocketAddr = format!("{}:{}", h.ip, h.port).parse().map_err(|_| "adresse invalide".to_string())?;
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(20) {
            if std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(700)).is_ok() {
                return Ok(joined);
            }
            std::thread::sleep(Duration::from_millis(400));
        }
        Err("le réseau temporaire ne répond pas".into())
    }
}
