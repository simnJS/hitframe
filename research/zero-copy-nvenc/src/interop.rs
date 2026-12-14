//! Vulkan <-> CUDA interop: buffers allocated with ash as exportable memory
//! (VK_KHR_external_memory_fd, opaque fd), wrapped into wgpu buffers the
//! renderer writes to, and imported into CUDA as device pointers NVENC reads.
//! Plus a Vulkan timeline semaphore that wgpu signals on each submission.

use std::{ffi::CStr, os::fd::RawFd, sync::Arc};

use anyhow::{Context, Result, bail, ensure};
use ash::vk;
use cudarc::driver::{CudaContext, sys};
use wgpu::hal::api::Vulkan;

/// Raw Vulkan handles borrowed from wgpu's device.
#[derive(Clone)]
pub struct Vk {
    pub instance: ash::Instance,
    pub device: ash::Device,
    pub physical: vk::PhysicalDevice,
    external_memory_fd: ash::khr::external_memory_fd::Device,
}

impl Vk {
    pub fn new(device: &wgpu::Device) -> Result<Vk> {
        // SAFETY: only used to read handles; wgpu keeps the device alive
        // longer than every object made from these handles (see `Drop`s).
        let hal = unsafe { device.as_hal::<Vulkan>() }.context("wgpu device is not Vulkan")?;
        let has = |name: &CStr| hal.enabled_device_extensions().contains(&name);
        ensure!(
            has(ash::khr::external_memory_fd::NAME),
            "VK_KHR_external_memory_fd not enabled on the wgpu device"
        );
        let instance = hal.shared_instance().raw_instance().clone();
        let device = hal.raw_device().clone();
        let external_memory_fd = ash::khr::external_memory_fd::Device::new(&instance, &device);
        Ok(Vk {
            instance,
            device,
            physical: hal.raw_physical_device(),
            external_memory_fd,
        })
    }

    /// Physical device UUID, to pick the same GPU in CUDA.
    pub fn uuid(&self) -> [u8; 16] {
        let mut id = vk::PhysicalDeviceIDProperties::default();
        let mut props = vk::PhysicalDeviceProperties2::default().push_next(&mut id);
        unsafe {
            self.instance
                .get_physical_device_properties2(self.physical, &mut props)
        };
        id.device_uuid
    }
}

/// The CUDA device that is the same GPU as the Vulkan one.
pub fn cuda_context(vk: &Vk) -> Result<Arc<CudaContext>> {
    let uuid = vk.uuid();
    let count = CudaContext::device_count().context("CUDA driver unavailable")?;
    for ordinal in 0..count as usize {
        let ctx = CudaContext::new(ordinal)?;
        let id = ctx.uuid()?;
        if id.bytes.iter().map(|&b| b as u8).eq(uuid) {
            return Ok(ctx);
        }
    }
    bail!("no CUDA device matches the Vulkan device UUID")
}

/// A device-local buffer shared by wgpu (storage, written by the pack pass)
/// and CUDA (device pointer handed to NVENC).
pub struct SharedBuffer {
    pub buffer: wgpu::Buffer,
    pub dptr: sys::CUdeviceptr,
    ext: sys::CUexternalMemory,
    ctx: Arc<CudaContext>,
}

impl SharedBuffer {
    pub fn new(
        device: &wgpu::Device,
        vk: &Vk,
        ctx: &Arc<CudaContext>,
        size: u64,
    ) -> Result<SharedBuffer> {
        let handle = vk::ExternalMemoryHandleTypeFlags::OPAQUE_FD;
        let d = &vk.device;
        unsafe {
            let mut ext_info = vk::ExternalMemoryBufferCreateInfo::default().handle_types(handle);
            let raw = d.create_buffer(
                &vk::BufferCreateInfo::default()
                    .size(size)
                    .usage(
                        vk::BufferUsageFlags::STORAGE_BUFFER
                            | vk::BufferUsageFlags::TRANSFER_SRC
                            | vk::BufferUsageFlags::TRANSFER_DST,
                    )
                    .sharing_mode(vk::SharingMode::EXCLUSIVE)
                    .push_next(&mut ext_info),
                None,
            )?;
            let mut dedicated_req = vk::MemoryDedicatedRequirements::default();
            let mut req2 = vk::MemoryRequirements2::default().push_next(&mut dedicated_req);
            d.get_buffer_memory_requirements2(
                &vk::BufferMemoryRequirementsInfo2::default().buffer(raw),
                &mut req2,
            );
            let req = req2.memory_requirements;
            let dedicated = dedicated_req.requires_dedicated_allocation == vk::TRUE
                || dedicated_req.prefers_dedicated_allocation == vk::TRUE;
            let props = vk
                .instance
                .get_physical_device_memory_properties(vk.physical);
            let type_index = (0..props.memory_type_count)
                .find(|&i| {
                    req.memory_type_bits & (1 << i) != 0
                        && props.memory_types[i as usize]
                            .property_flags
                            .contains(vk::MemoryPropertyFlags::DEVICE_LOCAL)
                })
                .context("no device-local memory type for the shared buffer")?;
            let mut export = vk::ExportMemoryAllocateInfo::default().handle_types(handle);
            let mut dedicated_info = vk::MemoryDedicatedAllocateInfo::default().buffer(raw);
            let mut alloc = vk::MemoryAllocateInfo::default()
                .allocation_size(req.size)
                .memory_type_index(type_index)
                .push_next(&mut export);
            if dedicated {
                alloc = alloc.push_next(&mut dedicated_info);
            }
            let memory = d.allocate_memory(&alloc, None)?;
            d.bind_buffer_memory(raw, memory, 0)?;
            let fd: RawFd = vk.external_memory_fd.get_memory_fd(
                &vk::MemoryGetFdInfoKHR::default()
                    .memory(memory)
                    .handle_type(handle),
            )?;

            // wgpu owns the buffer and its memory from here on (freed when the
            // wgpu buffer is destroyed, after CUDA released its import).
            let hal_buffer = wgpu::hal::vulkan::Buffer::from_raw_managed(raw, memory, 0, req.size);
            let buffer = device.create_buffer_from_hal::<Vulkan>(
                hal_buffer,
                &wgpu::BufferDescriptor {
                    label: Some("nvenc-input"),
                    size,
                    usage: wgpu::BufferUsages::STORAGE
                        | wgpu::BufferUsages::COPY_SRC
                        | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                },
            );

            // CUDA import (takes ownership of the fd on success).
            ctx.bind_to_thread()?;
            let desc = sys::CUDA_EXTERNAL_MEMORY_HANDLE_DESC {
                type_: sys::CUexternalMemoryHandleType::CU_EXTERNAL_MEMORY_HANDLE_TYPE_OPAQUE_FD,
                handle: sys::CUDA_EXTERNAL_MEMORY_HANDLE_DESC_st__bindgen_ty_1 { fd },
                size: req.size,
                flags: if dedicated {
                    sys::CUDA_EXTERNAL_MEMORY_DEDICATED
                } else {
                    0
                },
                reserved: [0; 16],
            };
            let mut ext = std::ptr::null_mut();
            if let Err(e) = sys::cuImportExternalMemory(&mut ext, &desc).result() {
                libc::close(fd);
                return Err(e).context("cuImportExternalMemory");
            }
            let bdesc = sys::CUDA_EXTERNAL_MEMORY_BUFFER_DESC {
                offset: 0,
                size,
                flags: 0,
                reserved: [0; 16],
            };
            let mut dptr = 0;
            sys::cuExternalMemoryGetMappedBuffer(&mut dptr, ext, &bdesc)
                .result()
                .context("cuExternalMemoryGetMappedBuffer")?;
            Ok(SharedBuffer {
                buffer,
                dptr,
                ext,
                ctx: ctx.clone(),
            })
        }
    }
}

impl Drop for SharedBuffer {
    fn drop(&mut self) {
        unsafe {
            let _ = self.ctx.bind_to_thread();
            let _ = sys::cuMemFree_v2(self.dptr).result();
            let _ = sys::cuDestroyExternalMemory(self.ext).result();
        }
    }
}

/// Timeline semaphore signalled by wgpu submissions, waited on by the
/// encoder threads (CPU wait, no wgpu lock held).
pub struct Timeline {
    device: ash::Device,
    pub raw: vk::Semaphore,
}

impl Timeline {
    pub fn new(vk: &Vk) -> Result<Timeline> {
        let mut ty = vk::SemaphoreTypeCreateInfo::default()
            .semaphore_type(vk::SemaphoreType::TIMELINE)
            .initial_value(0);
        let raw = unsafe {
            vk.device
                .create_semaphore(&vk::SemaphoreCreateInfo::default().push_next(&mut ty), None)
        }?;
        Ok(Timeline {
            device: vk.device.clone(),
            raw,
        })
    }

    /// Make the next `queue.submit` signal `value` when it completes.
    pub fn signal_on_next_submit(&self, queue: &wgpu::Queue, value: u64) -> Result<()> {
        let hal = unsafe { queue.as_hal::<Vulkan>() }.context("wgpu queue is not Vulkan")?;
        hal.add_signal_semaphore(self.raw, Some(value));
        Ok(())
    }

    pub fn handle(&self) -> TimelineHandle {
        TimelineHandle {
            device: self.device.clone(),
            raw: self.raw,
        }
    }
}

impl Drop for Timeline {
    fn drop(&mut self) {
        // The owner waited for the GPU (and the encoder threads) first.
        unsafe { self.device.destroy_semaphore(self.raw, None) };
    }
}

/// Wait-only handle for another thread (the `Timeline` outlives it).
#[derive(Clone)]
pub struct TimelineHandle {
    device: ash::Device,
    raw: vk::Semaphore,
}

impl TimelineHandle {
    pub fn wait(&self, value: u64) -> Result<()> {
        let sems = [self.raw];
        let values = [value];
        unsafe {
            self.device.wait_semaphores(
                &vk::SemaphoreWaitInfo::default()
                    .semaphores(&sems)
                    .values(&values),
                u64::MAX,
            )
        }?;
        Ok(())
    }
}
