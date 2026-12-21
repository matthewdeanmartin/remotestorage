//! ESP-IDF glue: records in an NVS partition, and mDNS names for the
//! origins that share the board's single address.
use crate::store::Records;
use esp_idf_svc::nvs::{EspNvs, EspNvsPartition, NvsCustom};
use esp_idf_svc::sys;
use std::ffi::{CStr, CString};
use std::io;
use std::sync::Mutex;

/// Records in one namespace of a dedicated NVS data partition. NVS writes
/// each item atomically and levels wear, so it is the database: nothing
/// here rewrites more than the record that changed.
pub struct NvsRecords {
    nvs: Mutex<EspNvs<NvsCustom>>,
    partition: CString,
    namespace: CString,
}

fn nvs_error(e: sys::EspError) -> io::Error {
    io::Error::other(format!("NVS: {e}"))
}

impl NvsRecords {
    pub fn new(
        partition: EspNvsPartition<NvsCustom>,
        partition_name: &str,
        namespace: &str,
    ) -> Result<Self, sys::EspError> {
        Ok(Self {
            nvs: Mutex::new(EspNvs::new(partition, namespace, true)?),
            partition: CString::new(partition_name).expect("partition name"),
            namespace: CString::new(namespace).expect("namespace"),
        })
    }

    fn keys(&self) -> io::Result<Vec<String>> {
        // Hold the lock so no write changes the namespace mid-iteration.
        let _guard = self.nvs.lock().unwrap_or_else(|e| e.into_inner());
        let mut keys = Vec::new();
        let mut it: sys::nvs_iterator_t = std::ptr::null_mut();
        // SAFETY: valid NUL-terminated names; the iterator is released below.
        let mut err = unsafe {
            sys::nvs_entry_find(
                self.partition.as_ptr(),
                self.namespace.as_ptr(),
                sys::nvs_type_t_NVS_TYPE_ANY,
                &mut it,
            )
        };
        while err == sys::ESP_OK {
            let mut info: sys::nvs_entry_info_t = Default::default();
            // SAFETY: `it` is a live iterator from nvs_entry_find/next.
            unsafe { sys::nvs_entry_info(it, &mut info) };
            let key = unsafe { CStr::from_ptr(info.key.as_ptr()) };
            keys.push(key.to_string_lossy().into_owned());
            err = unsafe { sys::nvs_entry_next(&mut it) };
        }
        // SAFETY: releasing a null iterator is allowed.
        unsafe { sys::nvs_release_iterator(it) };
        if err != sys::ESP_ERR_NVS_NOT_FOUND as sys::esp_err_t {
            return Err(io::Error::other(format!("NVS iteration failed: {err}")));
        }
        keys.sort();
        keys.dedup();
        Ok(keys)
    }
}

impl Records for NvsRecords {
    fn load(&self) -> io::Result<Vec<(String, Vec<u8>)>> {
        let mut out = Vec::new();
        for key in self.keys()? {
            if let Some(value) = self.get(&key)? {
                out.push((key, value));
            }
        }
        Ok(out)
    }
    fn get(&self, key: &str) -> io::Result<Option<Vec<u8>>> {
        let nvs = self.nvs.lock().unwrap_or_else(|e| e.into_inner());
        let Some(len) = nvs.blob_len(key).map_err(nvs_error)? else {
            return Ok(None);
        };
        let mut buf = vec![0; len];
        let got = nvs.get_blob(key, &mut buf).map_err(nvs_error)?;
        Ok(got.map(|bytes| bytes.to_vec()))
    }
    fn set(&self, key: &str, value: &[u8]) -> io::Result<()> {
        let nvs = self.nvs.lock().unwrap_or_else(|e| e.into_inner());
        nvs.set_blob(key, value).map_err(nvs_error)
    }
    fn remove(&self, key: &str) -> io::Result<()> {
        let nvs = self.nvs.lock().unwrap_or_else(|e| e.into_inner());
        nvs.remove(key).map(|_| ()).map_err(nvs_error)
    }
    /// NVS entries (32 bytes each) in use and in total. One page is kept
    /// free for NVS's own compaction, so "total" is never fully usable.
    fn capacity(&self) -> Option<(u64, u64)> {
        let mut stats: sys::nvs_stats_t = Default::default();
        // SAFETY: valid NUL-terminated partition name and output struct.
        let err = unsafe { sys::nvs_get_stats(self.partition.as_ptr(), &mut stats) };
        (err == sys::ESP_OK).then_some((stats.used_entries as u64, stats.total_entries as u64))
    }
}

/// (total, free) bytes of the FAT volume mounted at `/data`.
pub fn fat_space() -> Option<(u64, u64)> {
    let (mut total, mut free) = (0u64, 0u64);
    // SAFETY: static NUL-terminated path and valid out pointers.
    let err = unsafe { sys::esp_vfs_fat_info(c"/data".as_ptr(), &mut total, &mut free) };
    (err == sys::ESP_OK).then_some((total, free))
}

/// The station interface's IPv4 address (network byte order), if any.
pub fn station_ip() -> Option<u32> {
    // SAFETY: the interface key is a static NUL-terminated string; the
    // handle is owned by ESP-IDF and only read.
    unsafe {
        let netif = sys::esp_netif_get_handle_from_ifkey(c"WIFI_STA_DEF".as_ptr());
        if netif.is_null() {
            return None;
        }
        let mut info: sys::esp_netif_ip_info_t = Default::default();
        if sys::esp_netif_get_ip_info(netif, &mut info) != sys::ESP_OK || info.ip.addr == 0 {
            return None;
        }
        Some(info.ip.addr)
    }
}

/// Extra mDNS host names (`rs-storage.local`, ...) answered with the
/// board's own address, kept current when DHCP changes it.
pub struct Aliases {
    names: Vec<CString>,
    address: Option<u32>,
}

impl Aliases {
    pub fn new(names: &[&str]) -> Self {
        Self {
            names: names
                .iter()
                .map(|n| CString::new(*n).expect("host name"))
                .collect(),
            address: None,
        }
    }

    /// Cheap; call often. Publishes the names once an address exists and
    /// again whenever it changes.
    pub fn refresh(&mut self) {
        let Some(ip) = station_ip() else {
            return;
        };
        if self.address == Some(ip) {
            return;
        }
        let mut address: sys::mdns_ip_addr_t = Default::default();
        address.addr.type_ = sys::ESP_IPADDR_TYPE_V4 as u8;
        address.addr.u_addr.ip4.addr = ip;
        address.next = std::ptr::null_mut();
        for name in &self.names {
            // SAFETY: mDNS copies the name and address list.
            let err = unsafe {
                if self.address.is_some() {
                    sys::mdns_delegate_hostname_set_address(name.as_ptr(), &address)
                } else {
                    sys::mdns_delegate_hostname_add(name.as_ptr(), &address)
                }
            };
            if err != sys::ESP_OK {
                log::warn!("mDNS alias {:?}: error {err}", name);
            }
        }
        let [a, b, c, d] = ip.to_le_bytes();
        log::info!("mDNS aliases {:?} -> {a}.{b}.{c}.{d}", self.names);
        self.address = Some(ip);
    }
}
