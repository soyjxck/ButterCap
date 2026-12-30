//! Tiny Vulkan program with one frame in flight. It asks the system loader
//! for a Win32 surface and a present queue, and knows nothing about add-ons.
#![windows_subsystem = "windows"]

use ash::{Entry, khr, vk};
use buttercap_graphics_test::{HEIGHT, TestResult, WIDTH, frames, run, runtime_demo};
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::process::ExitCode;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;

fn main() -> ExitCode {
    if runtime_demo() {
        run("ButterCap Runtime Demo  ·  Vulkan", render)
    } else {
        run("Vulkan", render)
    }
}

// Each guard borrows its owner and runs before that owner's own guard. This
// keeps failed initialisation paths and normal teardown in the same order.
struct Cleanup<F: Fn()>(F);

impl<F: Fn()> Drop for Cleanup<F> {
    fn drop(&mut self) {
        (self.0)();
    }
}

fn render(window: HWND) -> TestResult {
    unsafe {
        // Resolve the loader from the Windows system directory, including on
        // x86, instead of looking for a Vulkan library beside the test EXE.
        let mut directory = [0u16; 1024];
        let len = GetSystemDirectoryW(Some(&mut directory)) as usize;
        if len == 0 || len >= directory.len() {
            return Err("No Windows system directory".into());
        }
        let path = PathBuf::from(OsString::from_wide(&directory[..len])).join("vulkan-1.dll");
        let entry = Entry::load_from(path)?;
        let extensions = [
            khr::surface::NAME.as_ptr(),
            khr::win32_surface::NAME.as_ptr(),
        ];
        let info = vk::ApplicationInfo::default()
            .application_name(c"Local graphics test")
            .api_version(vk::API_VERSION_1_1);
        let config = vk::InstanceCreateInfo::default()
            .application_info(&info)
            .enabled_extension_names(&extensions);
        let instance = entry.create_instance(&config, None)?;
        let _instance = Cleanup(|| instance.destroy_instance(None));
        let surfaces = khr::surface::Instance::new(&entry, &instance);
        let win32 = khr::win32_surface::Instance::new(&entry, &instance);
        let descriptor = vk::Win32SurfaceCreateInfoKHR::default()
            .hinstance(GetModuleHandleW(None)?.0 as isize)
            .hwnd(window.0 as isize);
        let surface = win32.create_win32_surface(&descriptor, None)?;
        let _surface = Cleanup(|| surfaces.destroy_surface(surface, None));
        let mut target = None;
        'device: for gpu in instance.enumerate_physical_devices()? {
            let queues = instance.get_physical_device_queue_family_properties(gpu);
            for (index, queue) in queues.iter().enumerate() {
                let family = index as u32;
                if queue.queue_flags.contains(vk::QueueFlags::GRAPHICS)
                    && surfaces.get_physical_device_surface_support(gpu, family, surface)?
                {
                    target = Some((gpu, family));
                    break 'device;
                }
            }
        }
        let (gpu, family) = target.ok_or("No graphics queue with Win32 presentation support")?;
        let priorities = [1.0];
        let queues = [vk::DeviceQueueCreateInfo::default()
            .queue_family_index(family)
            .queue_priorities(&priorities)];
        let extensions = [khr::swapchain::NAME.as_ptr()];
        let config = vk::DeviceCreateInfo::default()
            .queue_create_infos(&queues)
            .enabled_extension_names(&extensions);
        let device = instance.create_device(gpu, &config, None)?;
        let _device = Cleanup(|| device.destroy_device(None));
        let queue = device.get_device_queue(family, 0);
        let caps = surfaces.get_physical_device_surface_capabilities(gpu, surface)?;
        let usage = vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_DST;
        if !caps.supported_usage_flags.contains(usage) {
            return Err("No transfer-capable Vulkan swap chain".into());
        }
        let formats = surfaces.get_physical_device_surface_formats(gpu, surface)?;
        let format = formats.first().ok_or("No Vulkan surface format")?;
        let mut count = caps.min_image_count.max(2);
        if caps.max_image_count != 0 {
            count = count.min(caps.max_image_count);
        }
        let mut extent = caps.current_extent;
        if extent.width == u32::MAX {
            extent.width = WIDTH.clamp(caps.min_image_extent.width, caps.max_image_extent.width);
            extent.height =
                HEIGHT.clamp(caps.min_image_extent.height, caps.max_image_extent.height);
        }
        let config = vk::SwapchainCreateInfoKHR::default()
            .surface(surface)
            .min_image_count(count)
            .image_format(format.format)
            .image_color_space(format.color_space)
            .image_extent(extent)
            .image_array_layers(1)
            .image_usage(usage)
            .image_sharing_mode(vk::SharingMode::EXCLUSIVE)
            .pre_transform(caps.current_transform)
            .composite_alpha(vk::CompositeAlphaFlagsKHR::OPAQUE)
            .present_mode(vk::PresentModeKHR::FIFO)
            .clipped(true);
        let swaps = khr::swapchain::Device::new(&instance, &device);
        let swap = swaps.create_swapchain(&config, None)?;
        let _swap = Cleanup(|| swaps.destroy_swapchain(swap, None));
        let images = swaps.get_swapchain_images(swap)?;
        let pool_config = vk::CommandPoolCreateInfo::default().queue_family_index(family);
        let pool = device.create_command_pool(&pool_config, None)?;
        let _pool = Cleanup(|| device.destroy_command_pool(pool, None));
        let allocation = vk::CommandBufferAllocateInfo::default()
            .command_pool(pool)
            .command_buffer_count(1)
            .level(vk::CommandBufferLevel::PRIMARY);
        let cmd = device.allocate_command_buffers(&allocation)?[0];
        let acquired = device.create_semaphore(&vk::SemaphoreCreateInfo::default(), None)?;
        let _acquired = Cleanup(|| device.destroy_semaphore(acquired, None));
        // Reuse a present semaphore only when acquiring that image again.
        let mut ready = Vec::with_capacity(images.len());
        for _ in &images {
            let api = &device;
            let sem = api.create_semaphore(&vk::SemaphoreCreateInfo::default(), None)?;
            ready.push((sem, Cleanup(move || api.destroy_semaphore(sem, None))));
        }
        let _idle = Cleanup(|| {
            let _ = device.device_wait_idle();
        });
        let range = vk::ImageSubresourceRange::default()
            .aspect_mask(vk::ImageAspectFlags::COLOR)
            .level_count(1)
            .layer_count(1);
        let transfer = vk::PipelineStageFlags::TRANSFER;
        frames(window, |phase| {
            let (index, _) =
                swaps.acquire_next_image(swap, 1_000_000_000, acquired, vk::Fence::null())?;
            let image = images[index as usize];
            device.reset_command_pool(pool, vk::CommandPoolResetFlags::empty())?;
            device.begin_command_buffer(cmd, &vk::CommandBufferBeginInfo::default())?;
            let target = vk::ImageLayout::TRANSFER_DST_OPTIMAL;
            let barrier = vk::ImageMemoryBarrier::default()
                .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .image(image)
                .subresource_range(range);
            let write = barrier
                .old_layout(vk::ImageLayout::UNDEFINED)
                .new_layout(target)
                .dst_access_mask(vk::AccessFlags::TRANSFER_WRITE);
            device.cmd_pipeline_barrier(
                cmd,
                vk::PipelineStageFlags::TOP_OF_PIPE,
                transfer,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &[write],
            );
            let colour = vk::ClearColorValue {
                float32: [1., 0.82, 0.2 + phase * 0.35, 1.],
            };
            device.cmd_clear_color_image(cmd, image, target, &colour, &[range]);
            let release = barrier
                .old_layout(target)
                .new_layout(vk::ImageLayout::PRESENT_SRC_KHR)
                .src_access_mask(vk::AccessFlags::TRANSFER_WRITE);
            device.cmd_pipeline_barrier(
                cmd,
                transfer,
                vk::PipelineStageFlags::BOTTOM_OF_PIPE,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &[release],
            );
            device.end_command_buffer(cmd)?;
            let signal = [ready[index as usize].0];
            device.queue_submit(
                queue,
                &[vk::SubmitInfo::default()
                    .wait_semaphores(&[acquired])
                    .wait_dst_stage_mask(&[transfer])
                    .command_buffers(&[cmd])
                    .signal_semaphores(&signal)],
                vk::Fence::null(),
            )?;
            swaps.queue_present(
                queue,
                &vk::PresentInfoKHR::default()
                    .wait_semaphores(&signal)
                    .swapchains(&[swap])
                    .image_indices(&[index]),
            )?;
            device.queue_wait_idle(queue)?;
            Ok(())
        })
    }
}
