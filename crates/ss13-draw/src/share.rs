//! Finished pictures in memory of the chip that the window's own drawing can use as it is, by a file descriptor (dmabuf). Fetching
//! them and handing them back took a small computer more time than everything else.
use ash::vk;
use std::ffi::CStr;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use wgpu::hal::api::Vulkan;

const NEEDED: [&CStr; 2] = [ash::khr::external_memory_fd::NAME, ash::ext::external_memory_dma_buf::NAME];
const DMABUF: vk::ExternalMemoryHandleTypeFlags = vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT;

/// The chip, able to share. `None`: it can not.
pub(crate) fn open(chip: &wgpu::Adapter, limits: &wgpu::Limits) -> Option<(wgpu::Device, wgpu::Queue)> {
    let opened = {
        // SAFETY: only used here.
        let hal = unsafe { chip.as_hal::<Vulkan>() }?;
        if !NEEDED.iter().all(|e| hal.physical_device_capabilities().supports_extension(e)) {
            return None;
        }
        // SAFETY: it only adds what the chip says it has.
        unsafe {
            hal.open_with_callback(wgpu::Features::empty(), limits, &wgpu::MemoryHints::default(), Some(Box::new(|a| {
                for e in NEEDED {
                    if !a.extensions.contains(&e) {
                        a.extensions.push(e);
                    }
                }
            })))
        }
        .ok()?
    };
    // SAFETY: made from this very adapter, with these features and limits.
    unsafe { chip.create_device_from_hal::<Vulkan>(opened, &wgpu::DeviceDescriptor { required_limits: limits.clone(), ..Default::default() }) }.ok()
}

/// One picture's memory: pixels line by line, red, green, blue, alpha.
pub(crate) struct Shared {
    pub layer: super::Layer,
    fd: Arc<OwnedFd>,
    stride: u32,
    offset: u32,
    used: Arc<AtomicBool>,
}

/// A finished picture. Its memory is painted on again when this is dropped.
pub struct Picture {
    fd: Arc<OwnedFd>,
    pub stride: u32,
    pub offset: u32,
    used: Arc<AtomicBool>,
}

impl Picture {
    /// Good until this is dropped.
    pub fn fd(&self) -> RawFd {
        self.fd.as_raw_fd()
    }
}

impl Drop for Picture {
    fn drop(&mut self) {
        self.used.store(false, Ordering::Release);
    }
}

impl Shared {
    pub fn free(&self) -> bool {
        !self.used.load(Ordering::Acquire)
    }

    pub fn take(&self) -> Picture {
        self.used.store(true, Ordering::Release);
        Picture { fd: self.fd.clone(), stride: self.stride, offset: self.offset, used: self.used.clone() }
    }

    pub fn new(device: &wgpu::Device, (width, height): (u32, u32)) -> Option<Shared> {
        let size = wgpu::Extent3d { width, height, depth_or_array_layers: 1 };
        // SAFETY: plain Vulkan, each thing made with what was made before it; wgpu gets the image and its memory and frees both.
        let (made, fd, layout) = unsafe {
            let hal = device.as_hal::<Vulkan>()?;
            let raw = hal.raw_device();
            let mut outside = vk::ExternalMemoryImageCreateInfo::default().handle_types(DMABUF);
            let info = vk::ImageCreateInfo::default()
                .image_type(vk::ImageType::TYPE_2D)
                .format(vk::Format::R8G8B8A8_UNORM)
                .extent(vk::Extent3D { width, height, depth: 1 })
                .mip_levels(1)
                .array_layers(1)
                .samples(vk::SampleCountFlags::TYPE_1)
                .tiling(vk::ImageTiling::LINEAR)
                .usage(vk::ImageUsageFlags::TRANSFER_DST | vk::ImageUsageFlags::COLOR_ATTACHMENT)
                .push_next(&mut outside);
            let image = raw.create_image(&info, None).ok()?;
            let need = raw.get_image_memory_requirements(image);
            let (mut alone, mut export) = (vk::MemoryDedicatedAllocateInfo::default().image(image), vk::ExportMemoryAllocateInfo::default().handle_types(DMABUF));
            let ask = vk::MemoryAllocateInfo::default().allocation_size(need.size).memory_type_index(need.memory_type_bits.trailing_zeros()).push_next(&mut alone).push_next(&mut export);
            let Ok(memory) = raw.allocate_memory(&ask, None) else {
                raw.destroy_image(image, None);
                return None;
            };
            let fd = raw.bind_image_memory(image, memory, 0).ok().and_then(|_| {
                let files = ash::khr::external_memory_fd::Device::new(hal.shared_instance().raw_instance(), raw);
                files.get_memory_fd(&vk::MemoryGetFdInfoKHR::default().memory(memory).handle_type(DMABUF)).ok()
            });
            let Some(fd) = fd else {
                raw.destroy_image(image, None);
                raw.free_memory(memory, None);
                return None;
            };
            let layout = raw.get_image_subresource_layout(image, vk::ImageSubresource { aspect_mask: vk::ImageAspectFlags::COLOR, mip_level: 0, array_layer: 0 });
            let told = wgpu::hal::TextureDescriptor {
                label: None,
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: super::FORMAT,
                usage: wgpu::TextureUses::COPY_DST | wgpu::TextureUses::COLOR_TARGET,
                memory_flags: wgpu::hal::MemoryFlags::empty(),
                view_formats: vec![],
            };
            (hal.texture_from_raw(image, &told, None, wgpu::hal::vulkan::TextureMemory::Dedicated(memory)), OwnedFd::from_raw_fd(fd), layout)
        };
        let told = wgpu::TextureDescriptor {
            label: None,
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: super::FORMAT,
            usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        };
        // SAFETY: made by this device, as told, and nothing is in it yet.
        let texture = unsafe { device.create_texture_from_hal::<Vulkan>(made, &told, wgpu::TextureUses::UNINITIALIZED) };
        let view = texture.create_view(&Default::default());
        Some(Shared { layer: super::Layer { texture, view }, fd: Arc::new(fd), stride: layout.row_pitch as u32, offset: layout.offset as u32, used: Arc::default() })
    }
}
