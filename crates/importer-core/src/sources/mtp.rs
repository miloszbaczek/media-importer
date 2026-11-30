use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MtpDeviceInfo {
    pub id: String,
    pub name: String,
    pub manufacturer: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MtpMediaItem {
    pub device_id: String,
    pub object_id: String,
    pub name: String,
    pub relative_path: String,
    pub size_bytes: u64,
}

#[cfg(windows)]
mod win {
    use super::{MtpDeviceInfo, MtpMediaItem};
    use crate::formats::classify_extension;
    use anyhow::{Context, Result};
    use std::path::Path;
    use windows::core::{PCWSTR, PWSTR};
    use windows::Win32::Devices::PortableDevices::{
        IPortableDevice, IPortableDeviceContent, IPortableDeviceManager,
        IPortableDeviceProperties, IPortableDeviceResources, PortableDevice,
        PortableDeviceManager, PortableDeviceValues, WPD_CONTENT_TYPE_FOLDER,
        WPD_CONTENT_TYPE_FUNCTIONAL_OBJECT, WPD_OBJECT_CONTENT_TYPE, WPD_OBJECT_NAME,
        WPD_OBJECT_ORIGINAL_FILE_NAME, WPD_OBJECT_SIZE, WPD_RESOURCE_DEFAULT,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED, STGM_READ,
    };
    use windows::Win32::UI::Shell::PropertiesSystem::PROPERTYKEY;

    struct ComGuard;
    impl ComGuard {
        fn new() -> Result<Self> {
            unsafe {
                let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                // S_OK (0) or S_FALSE (1) or RPC_E_CHANGED_MODE (0x80010106) are fine
                let _ = hr;
            }
            Ok(Self)
        }
    }
    impl Drop for ComGuard {
        fn drop(&mut self) {
            unsafe { CoUninitialize() };
        }
    }

    fn pwstr_to_string(p: PWSTR) -> String {
        if p.is_null() {
            return String::new();
        }
        unsafe { p.to_string().unwrap_or_default() }
    }

    pub fn list_devices() -> Result<Vec<MtpDeviceInfo>> {
        let _com = ComGuard::new()?;
        unsafe {
            let mgr: IPortableDeviceManager =
                CoCreateInstance(&PortableDeviceManager, None, CLSCTX_INPROC_SERVER)
                    .context("Failed to create PortableDeviceManager")?;

            let mut count: u32 = 0;
            let _ = mgr.GetDevices(std::ptr::null_mut(), &mut count);
            if count == 0 {
                return Ok(Vec::new());
            }

            let mut ids = vec![PWSTR::null(); count as usize];
            mgr.GetDevices(ids.as_mut_ptr(), &mut count)?;

            let mut devices = Vec::new();
            for raw_id in ids.into_iter().take(count as usize) {
                let id_str = pwstr_to_string(raw_id);
                let mut name_len: u32 = 0;
                let _ = mgr.GetDeviceFriendlyName(PCWSTR(raw_id.0), PWSTR::null(), &mut name_len);
                let mut name_buf = vec![0u16; name_len.max(1) as usize];
                if name_len > 0 {
                    let _ = mgr.GetDeviceFriendlyName(
                        PCWSTR(raw_id.0),
                        PWSTR(name_buf.as_mut_ptr()),
                        &mut name_len,
                    );
                }
                let name = String::from_utf16_lossy(&name_buf)
                    .trim_end_matches('\0')
                    .to_string();

                let mut mfg_len: u32 = 0;
                let _ = mgr.GetDeviceManufacturer(PCWSTR(raw_id.0), PWSTR::null(), &mut mfg_len);
                let mut mfg_buf = vec![0u16; mfg_len.max(1) as usize];
                if mfg_len > 0 {
                    let _ = mgr.GetDeviceManufacturer(
                        PCWSTR(raw_id.0),
                        PWSTR(mfg_buf.as_mut_ptr()),
                        &mut mfg_len,
                    );
                }
                let manufacturer = String::from_utf16_lossy(&mfg_buf)
                    .trim_end_matches('\0')
                    .to_string();

                CoTaskMemFree(Some(raw_id.0 as *const _));

                if !id_str.is_empty() {
                    devices.push(MtpDeviceInfo {
                        id: id_str,
                        name: if name.is_empty() { "Urządzenie MTP".into() } else { name },
                        manufacturer,
                    });
                }
            }
            Ok(devices)
        }
    }

    fn open_device(device_id: &str) -> Result<(IPortableDevice, IPortableDeviceContent)> {
        unsafe {
            let device: IPortableDevice =
                CoCreateInstance(&PortableDevice, None, CLSCTX_INPROC_SERVER)?;
            let client_info: windows::Win32::Devices::PortableDevices::IPortableDeviceValues =
                CoCreateInstance(&PortableDeviceValues, None, CLSCTX_INPROC_SERVER)?;
            let wide_id: Vec<u16> = device_id.encode_utf16().chain(Some(0)).collect();
            device.Open(PCWSTR(wide_id.as_ptr()), &client_info)?;
            let content = device.Content()?;
            Ok((device, content))
        }
    }

    pub fn scan_device_media(device_id: &str) -> Result<Vec<MtpMediaItem>> {
        let _com = ComGuard::new()?;
        let (_device, content) = open_device(device_id)?;
        let props = unsafe { content.Properties()? };

        let mut items = Vec::new();
        walk_folder(device_id, &content, &props, "DEVICE", "", &mut items)?;
        Ok(items)
    }

    fn walk_folder(
        device_id: &str,
        content: &IPortableDeviceContent,
        props: &IPortableDeviceProperties,
        folder_id: &str,
        rel_prefix: &str,
        out: &mut Vec<MtpMediaItem>,
    ) -> Result<()> {
        unsafe {
            let wide_folder: Vec<u16> = folder_id.encode_utf16().chain(Some(0)).collect();
            let enum_objs = content.EnumObjects(0, PCWSTR(wide_folder.as_ptr()), None)?;

            loop {
                let mut child_ids = [PWSTR::null(); 32];
                let mut fetched: u32 = 0;
                let hr = enum_objs.Next(&mut child_ids, &mut fetched);
                if fetched == 0 || hr.is_err() {
                    break;
                }

                for raw_child in child_ids.into_iter().take(fetched as usize) {
                    let child_id = pwstr_to_string(raw_child);
                    CoTaskMemFree(Some(raw_child.0 as *const _));

                    if let Ok((name, is_folder, size_bytes)) = inspect_object(props, &child_id) {
                        let rel = if rel_prefix.is_empty() {
                            name.clone()
                        } else {
                            format!("{rel_prefix}/{name}")
                        };
                        if is_folder {
                            let _ = walk_folder(device_id, content, props, &child_id, &rel, out);
                        } else if let Some(ext) = Path::new(&name).extension().and_then(|e| e.to_str())
                        {
                            if classify_extension(ext).is_some() {
                                out.push(MtpMediaItem {
                                    device_id: device_id.to_string(),
                                    object_id: child_id,
                                    name,
                                    relative_path: rel,
                                    size_bytes,
                                });
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn inspect_object(
        props: &IPortableDeviceProperties,
        object_id: &str,
    ) -> Result<(String, bool, u64)> {
        unsafe {
            let wide_id: Vec<u16> = object_id.encode_utf16().chain(Some(0)).collect();
            let keys: windows::Win32::Devices::PortableDevices::IPortableDeviceKeyCollection =
                CoCreateInstance(
                    &windows::Win32::Devices::PortableDevices::PortableDeviceKeyCollection,
                    None,
                    CLSCTX_INPROC_SERVER,
                )?;
            keys.Add(&WPD_OBJECT_NAME as *const PROPERTYKEY)?;
            keys.Add(&WPD_OBJECT_ORIGINAL_FILE_NAME as *const PROPERTYKEY)?;
            keys.Add(&WPD_OBJECT_CONTENT_TYPE as *const PROPERTYKEY)?;
            keys.Add(&WPD_OBJECT_SIZE as *const PROPERTYKEY)?;

            let values = props.GetValues(PCWSTR(wide_id.as_ptr()), &keys)?;
            let orig = values
                .GetStringValue(&WPD_OBJECT_ORIGINAL_FILE_NAME)
                .ok()
                .map(pwstr_and_free)
                .filter(|s| !s.is_empty());
            let name = orig
                .or_else(|| {
                    values
                        .GetStringValue(&WPD_OBJECT_NAME)
                        .ok()
                        .map(pwstr_and_free)
                })
                .unwrap_or_else(|| object_id.to_string());

            let is_folder = values
                .GetGuidValue(&WPD_OBJECT_CONTENT_TYPE)
                .map(|g| g == WPD_CONTENT_TYPE_FOLDER || g == WPD_CONTENT_TYPE_FUNCTIONAL_OBJECT)
                .unwrap_or(false);

            let size = values.GetUnsignedLargeIntegerValue(&WPD_OBJECT_SIZE).unwrap_or(0);
            Ok((name, is_folder, size))
        }
    }

    fn pwstr_and_free(p: PWSTR) -> String {
        let s = pwstr_to_string(p);
        unsafe { CoTaskMemFree(Some(p.0 as *const _)) };
        s
    }

    pub fn download_object(device_id: &str, object_id: &str, dest_path: &Path) -> Result<()> {
        let _com = ComGuard::new()?;
        let (_device, content) = open_device(device_id)?;
        unsafe {
            let resources: IPortableDeviceResources = content.Transfer()?;
            let wide_id: Vec<u16> = object_id.encode_utf16().chain(Some(0)).collect();
            let mut optimal_buf: u32 = 0;
            let mut stream = None;
            resources.GetStream(
                PCWSTR(wide_id.as_ptr()),
                &WPD_RESOURCE_DEFAULT,
                STGM_READ.0,
                &mut optimal_buf,
                &mut stream,
            )?;
            let stream = stream.context("Missing WPD stream")?;

            if let Some(parent) = dest_path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let mut file = std::fs::File::create(dest_path)?;
            let buf_size = optimal_buf.clamp(64 * 1024, 1024 * 1024) as usize;
            let mut buf = vec![0u8; buf_size];
            loop {
                let mut read_bytes: u32 = 0;
                let hr = stream.Read(
                    buf.as_mut_ptr() as *mut _,
                    buf.len() as u32,
                    Some(&mut read_bytes),
                );
                if read_bytes > 0 {
                    std::io::Write::write_all(&mut file, &buf[..read_bytes as usize])?;
                }
                if hr.is_err() || read_bytes == 0 {
                    break;
                }
            }
        }
        Ok(())
    }
}

pub fn list_mtp_devices() -> anyhow::Result<Vec<MtpDeviceInfo>> {
    #[cfg(windows)]
    {
        win::list_devices()
    }
    #[cfg(not(windows))]
    {
        Ok(Vec::new())
    }
}

pub fn scan_mtp_device(device_id: &str) -> anyhow::Result<Vec<MtpMediaItem>> {
    #[cfg(windows)]
    {
        win::scan_device_media(device_id)
    }
    #[cfg(not(windows))]
    {
        let _ = device_id;
        Ok(Vec::new())
    }
}

pub fn download_mtp_object(
    device_id: &str,
    object_id: &str,
    dest_path: &Path,
) -> anyhow::Result<()> {
    #[cfg(windows)]
    {
        win::download_object(device_id, object_id, dest_path)
    }
    #[cfg(not(windows))]
    {
        let _ = (device_id, object_id, dest_path);
        anyhow::bail!("MTP/WPD is only supported on Windows")
    }
}
