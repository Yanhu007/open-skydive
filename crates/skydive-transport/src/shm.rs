//! Cross-process OS shared-memory frame ring (`CreateFileMappingW` on Windows; `mmap` on Unix)
//! carrying generation-checked [`SharedMemoryDescriptorPayload`] zero-copy Local Sidecar frames.

#![allow(unsafe_code)]

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use bytes::Bytes;
use skydive_proto::SharedMemoryDescriptorPayload;

use crate::error::TransportError;

const SLOT_HEADER_BYTES: usize = 16; // 8-byte generation + 4-byte byte_len + 4-byte reserved

/// Cross-process OS shared-memory ring buffer backing `FrameType::SharedMemoryDescriptor` (`0x04`).
pub struct OsSharedFrameRing {
    name: String,
    slot_count: usize,
    slot_capacity: usize,
    stride: usize,
    total_bytes: usize,
    next_slot: AtomicU64,
    next_gen: AtomicU64,
    mapping: OsMapping,
}

impl std::fmt::Debug for OsSharedFrameRing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OsSharedFrameRing")
            .field("name", &self.name)
            .field("slot_count", &self.slot_count)
            .field("slot_capacity", &self.slot_capacity)
            .finish_non_exhaustive()
    }
}

// SAFETY: Concurrent readers/writers coordinate per-slot access via atomic generation/length
// headers (`Acquire`/`Release`) inside the fixed mapped memory region whose pointer remains
// valid until `OsMapping::drop`.
unsafe impl Send for OsSharedFrameRing {}
// SAFETY: Same synchronization guarantee across shared references.
unsafe impl Sync for OsSharedFrameRing {}

impl OsSharedFrameRing {
    /// Creates a new named OS shared-memory frame ring with `slot_count` slots of `slot_capacity` bytes.
    pub fn create(
        name: impl Into<String>,
        slot_count: usize,
        slot_capacity: usize,
    ) -> Result<Self, TransportError> {
        let name = name.into();
        let slot_count = slot_count.max(1);
        let slot_capacity = (slot_capacity.max(64) + 7) & !7;
        let stride = SLOT_HEADER_BYTES + slot_capacity;
        let total_bytes = stride
            .checked_mul(slot_count)
            .ok_or_else(|| TransportError::Io(std::io::Error::other("shm size overflow")))?;
        let mapping = OsMapping::create(&name, total_bytes)?;
        Ok(Self {
            name,
            slot_count,
            slot_capacity,
            stride,
            total_bytes,
            next_slot: AtomicU64::new(0),
            next_gen: AtomicU64::new(1),
            mapping,
        })
    }

    /// Opens an existing named OS shared-memory frame ring created by another process or handle.
    pub fn open(
        name: impl Into<String>,
        slot_count: usize,
        slot_capacity: usize,
    ) -> Result<Self, TransportError> {
        let name = name.into();
        let slot_count = slot_count.max(1);
        let slot_capacity = (slot_capacity.max(64) + 7) & !7;
        let stride = SLOT_HEADER_BYTES + slot_capacity;
        let total_bytes = stride
            .checked_mul(slot_count)
            .ok_or_else(|| TransportError::Io(std::io::Error::other("shm size overflow")))?;
        let mapping = OsMapping::open(&name, total_bytes)?;
        Ok(Self {
            name,
            slot_count,
            slot_capacity,
            stride,
            total_bytes,
            next_slot: AtomicU64::new(0),
            next_gen: AtomicU64::new(1),
            mapping,
        })
    }

    /// Returns the OS shared-memory name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Writes `frame` into the next ring slot and returns a generation-stamped descriptor.
    #[allow(clippy::cast_ptr_alignment)]
    pub fn write(&self, frame: &[u8]) -> Result<SharedMemoryDescriptorPayload, TransportError> {
        if frame.len() > self.slot_capacity {
            return Err(TransportError::Io(std::io::Error::other(format!(
                "frame size {} exceeds shm slot capacity {}",
                frame.len(),
                self.slot_capacity
            ))));
        }
        let raw_idx = self.next_slot.fetch_add(1, Ordering::Relaxed);
        let slot_index = usize::try_from(raw_idx % (self.slot_count as u64)).unwrap_or(0);
        let generation = self.next_gen.fetch_add(1, Ordering::AcqRel);
        let byte_len = u32::try_from(frame.len()).unwrap_or(u32::MAX);

        let slot_ptr = self.slot_ptr(slot_index);
        // SAFETY: `slot_ptr` is aligned within the valid `self.total_bytes` mapping; writing
        // payload before publishing `generation` with `Release` prevents torn reads.
        unsafe {
            let gen_atom = &*slot_ptr.cast::<AtomicU64>();
            let len_atom = &*slot_ptr.add(8).cast::<AtomicU32>();
            // Mark slot busy (`0`) while copying payload bytes.
            gen_atom.store(0, Ordering::Release);
            std::ptr::copy_nonoverlapping(
                frame.as_ptr(),
                slot_ptr.add(SLOT_HEADER_BYTES),
                frame.len(),
            );
            len_atom.store(byte_len, Ordering::Release);
            gen_atom.store(generation, Ordering::Release);
        }

        Ok(SharedMemoryDescriptorPayload {
            slot_generation: generation,
            ring_slot_index: u32::try_from(slot_index).unwrap_or(0),
            byte_len,
        })
    }

    /// Reads the frame referenced by `desc`, rejecting stale or overwritten generations.
    #[allow(clippy::cast_ptr_alignment)]
    pub fn read(&self, desc: SharedMemoryDescriptorPayload) -> Result<Bytes, TransportError> {
        let slot_index = desc.ring_slot_index as usize;
        if slot_index >= self.slot_count {
            return Err(TransportError::StaleShmSlot {
                slot: desc.ring_slot_index,
                expected: desc.slot_generation,
            });
        }
        let slot_ptr = self.slot_ptr(slot_index);
        // SAFETY: `slot_ptr` is within the valid mapping; double-check `generation` before and
        // after copying to detect concurrent wraparound overwrites.
        unsafe {
            let gen_atom = &*slot_ptr.cast::<AtomicU64>();
            let len_atom = &*slot_ptr.add(8).cast::<AtomicU32>();
            let g1 = gen_atom.load(Ordering::Acquire);
            if g1 != desc.slot_generation || g1 == 0 {
                return Err(TransportError::StaleShmSlot {
                    slot: desc.ring_slot_index,
                    expected: desc.slot_generation,
                });
            }
            let len = (len_atom.load(Ordering::Acquire) as usize).min(self.slot_capacity);
            let mut buf = vec![0u8; len];
            std::ptr::copy_nonoverlapping(slot_ptr.add(SLOT_HEADER_BYTES), buf.as_mut_ptr(), len);
            let g2 = gen_atom.load(Ordering::Acquire);
            if g2 != desc.slot_generation {
                return Err(TransportError::StaleShmSlot {
                    slot: desc.ring_slot_index,
                    expected: desc.slot_generation,
                });
            }
            Ok(Bytes::from(buf))
        }
    }

    fn slot_ptr(&self, slot_index: usize) -> *mut u8 {
        let offset = slot_index * self.stride;
        debug_assert!(offset + self.stride <= self.total_bytes);
        // SAFETY: Caller validates `slot_index < self.slot_count`.
        unsafe { self.mapping.as_mut_ptr().add(offset) }
    }
}

#[cfg(target_os = "windows")]
struct OsMapping {
    handle: windows_sys::Win32::Foundation::HANDLE,
    ptr: *mut u8,
}

#[cfg(target_os = "windows")]
impl OsMapping {
    fn create(name: &str, size: usize) -> Result<Self, TransportError> {
        use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::System::Memory::{
            CreateFileMappingW, FILE_MAP_ALL_ACCESS, MapViewOfFile, PAGE_READWRITE,
        };

        let wide: Vec<u16> = format!("Local\\{name}\0").encode_utf16().collect();
        let size_u64 = size as u64;
        let hi = u32::try_from(size_u64 >> 32).unwrap_or(0);
        let lo = u32::try_from(size_u64 & 0xFFFF_FFFF).unwrap_or(u32::MAX);
        // SAFETY: Standard Win32 pagefile-backed named shared memory creation.
        let handle = unsafe {
            CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                std::ptr::null(),
                PAGE_READWRITE,
                hi,
                lo,
                wide.as_ptr(),
            )
        };
        if handle.is_null() {
            return Err(TransportError::Io(std::io::Error::last_os_error()));
        }
        // SAFETY: `handle` is valid and mapped for `size` bytes.
        let view = unsafe { MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, size) };
        if view.Value.is_null() {
            // SAFETY: Close valid handle on mapping failure.
            unsafe { CloseHandle(handle) };
            return Err(TransportError::Io(std::io::Error::last_os_error()));
        }
        Ok(Self {
            handle,
            ptr: view.Value.cast::<u8>(),
        })
    }

    fn open(name: &str, size: usize) -> Result<Self, TransportError> {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Memory::{
            FILE_MAP_ALL_ACCESS, MapViewOfFile, OpenFileMappingW,
        };

        let wide: Vec<u16> = format!("Local\\{name}\0").encode_utf16().collect();
        // SAFETY: Opens existing named shared-memory section.
        let handle = unsafe { OpenFileMappingW(FILE_MAP_ALL_ACCESS, 0, wide.as_ptr()) };
        if handle.is_null() {
            return Err(TransportError::Io(std::io::Error::last_os_error()));
        }
        // SAFETY: `handle` is valid.
        let view = unsafe { MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, size) };
        if view.Value.is_null() {
            // SAFETY: Close handle on failure.
            unsafe { CloseHandle(handle) };
            return Err(TransportError::Io(std::io::Error::last_os_error()));
        }
        Ok(Self {
            handle,
            ptr: view.Value.cast::<u8>(),
        })
    }

    const fn as_mut_ptr(&self) -> *mut u8 {
        self.ptr
    }
}

#[cfg(target_os = "windows")]
impl Drop for OsMapping {
    fn drop(&mut self) {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Memory::{MEMORY_MAPPED_VIEW_ADDRESS, UnmapViewOfFile};
        // SAFETY: Unmaps the view and closes the handle created/opened by `OsMapping`.
        unsafe {
            if !self.ptr.is_null() {
                let _ = UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS {
                    Value: self.ptr.cast(),
                });
            }
            if !self.handle.is_null() {
                let _ = CloseHandle(self.handle);
            }
        }
    }
}

#[cfg(unix)]
struct OsMapping {
    ptr: *mut u8,
    len: usize,
    path: Option<std::path::PathBuf>,
}

#[cfg(unix)]
impl OsMapping {
    fn shm_path(name: &str) -> std::path::PathBuf {
        let safe: String = name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        std::env::temp_dir().join(format!("skydive-shm-{safe}.bin"))
    }

    fn map_file(file: &std::fs::File, size: usize) -> Result<*mut u8, TransportError> {
        use std::os::fd::AsRawFd as _;
        const PROT_READ_WRITE: i32 = 0x1 | 0x2;
        const MAP_SHARED: i32 = 0x01;
        unsafe extern "C" {
            fn mmap(
                addr: *mut std::ffi::c_void,
                len: usize,
                prot: i32,
                flags: i32,
                fd: i32,
                offset: i64,
            ) -> *mut std::ffi::c_void;
        }
        // SAFETY: `file` is valid and sized to `size` bytes.
        let ptr = unsafe {
            mmap(
                std::ptr::null_mut(),
                size,
                PROT_READ_WRITE,
                MAP_SHARED,
                file.as_raw_fd(),
                0,
            )
        };
        if ptr == (usize::MAX as *mut std::ffi::c_void) || ptr.is_null() {
            return Err(TransportError::Io(std::io::Error::last_os_error()));
        }
        Ok(ptr.cast::<u8>())
    }

    fn create(name: &str, size: usize) -> Result<Self, TransportError> {
        let path = Self::shm_path(name);
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(&path)?;
        file.set_len(size as u64)?;
        let ptr = Self::map_file(&file, size)?;
        Ok(Self {
            ptr,
            len: size,
            path: Some(path),
        })
    }

    fn open(name: &str, size: usize) -> Result<Self, TransportError> {
        let path = Self::shm_path(name);
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)?;
        let ptr = Self::map_file(&file, size)?;
        Ok(Self {
            ptr,
            len: size,
            path: None,
        })
    }

    const fn as_mut_ptr(&self) -> *mut u8 {
        self.ptr
    }
}

#[cfg(unix)]
impl Drop for OsMapping {
    fn drop(&mut self) {
        unsafe extern "C" {
            fn munmap(addr: *mut std::ffi::c_void, len: usize) -> i32;
        }
        // SAFETY: `self.ptr` and `self.len` come from a successful `mmap`.
        unsafe {
            if !self.ptr.is_null() {
                let _ = munmap(self.ptr.cast(), self.len);
            }
        }
        if let Some(path) = &self.path {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn os_shared_frame_ring_transfers_frames_across_mappings_and_detects_stale_slots() {
        let name = format!("open-skydive-shm-test-{}", std::process::id());
        let writer = OsSharedFrameRing::create(&name, 2, 1024).unwrap();
        let reader = OsSharedFrameRing::open(&name, 2, 1024).unwrap();

        let d1 = writer.write(b"RIFFframe1WEBP").unwrap();
        let d2 = writer.write(b"RIFFframe2WEBP").unwrap();
        assert_eq!(
            reader.read(d1).unwrap(),
            Bytes::from_static(b"RIFFframe1WEBP")
        );
        assert_eq!(
            reader.read(d2).unwrap(),
            Bytes::from_static(b"RIFFframe2WEBP")
        );

        // Overwrite slot 0 with generation 3; reading descriptor 1 must fail with StaleShmSlot.
        let d3 = writer.write(b"RIFFframe3WEBP").unwrap();
        assert!(matches!(
            reader.read(d1),
            Err(TransportError::StaleShmSlot { .. })
        ));
        assert_eq!(
            reader.read(d3).unwrap(),
            Bytes::from_static(b"RIFFframe3WEBP")
        );
    }
}
