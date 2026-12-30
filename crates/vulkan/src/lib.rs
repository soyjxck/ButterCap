//! ButterCap is an explicit Vulkan layer, discovered by the system Vulkan
//! loader only for the selected launch. No renderer objects are replaced.
//! https://github.com/KhronosGroup/Vulkan-Loader/blob/main/docs/LoaderLayerInterface.md
#![cfg(windows)]

mod loader;
mod pacing;

use ash::vk::{self, Handle};
use std::{
    collections::HashMap,
    ffi::{CStr, c_char},
    mem::transmute,
    path::Path,
    sync::{LazyLock, RwLock},
};

type VoidFn = vk::PFN_vkVoidFunction;
type RawFn = unsafe extern "system" fn();
const FAILED: vk::Result = vk::Result::ERROR_INITIALIZATION_FAILED;

#[derive(Clone, Copy)]
struct Instance {
    handle: vk::Instance,
    query: vk::PFN_vkGetInstanceProcAddr,
    physical: Option<loader::Physical>,
    active: bool,
}

#[derive(Clone, Copy)]
struct Device {
    query: vk::PFN_vkGetDeviceProcAddr,
    present: Option<vk::PFN_vkQueuePresentKHR>,
    create: Option<vk::PFN_vkCreateSwapchainKHR>,
    destroy: Option<vk::PFN_vkDestroySwapchainKHR>,
    active: bool,
}

// The Vulkan loader gives every dispatchable object in a dispatch chain
// the same first word. A physical device belongs to the instance chain and
// a queue belongs to the device chain. No graphics call runs under a map lock.
static INSTANCES: LazyLock<RwLock<HashMap<usize, Instance>>> = LazyLock::new(RwLock::default);
static DEVICES: LazyLock<RwLock<HashMap<usize, Device>>> = LazyLock::new(RwLock::default);

unsafe fn key(handle: impl Handle) -> usize {
    let address = handle.as_raw() as usize;
    if address == 0 {
        return 0;
    }
    // SAFETY: Callers pass only live Vulkan dispatchable handles.
    unsafe { *(address as *const usize) }
}

fn instance(key: usize) -> Option<Instance> {
    INSTANCES
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key)
        .copied()
}
fn device(key: usize) -> Option<Device> {
    DEVICES
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key)
        .copied()
}

fn selected_image() -> bool {
    // A launcher may pass its environment to helpers. Only pace the EXE
    // explicitly chosen by the user, even if a helper also uses Vulkan.
    let Some(image) = std::env::var_os("BUTTERCAP_VK_IMAGE") else {
        return false;
    };
    std::env::current_exe().is_ok_and(|actual| buttercap_ipc::same_path(&actual, Path::new(&image)))
}

// Exact PFN types on both sides keep the ABI check in the compiler. Vulkan
// uses type-erased function pointers only at the name-query boundary.
macro_rules! erase {
    ($function:ident, $signature:ty) => {{
        let callback: $signature = $function;
        Some(transmute::<$signature, RawFn>(callback))
    }};
}

unsafe fn device_override(name: &[u8], next: VoidFn) -> VoidFn {
    // A layer must not advertise an unsupported or disabled extension.
    next?;
    // SAFETY: Each name is paired with the corresponding Vulkan PFN type.
    unsafe {
        match name {
            b"vkGetDeviceProcAddr" => erase!(device_proc, vk::PFN_vkGetDeviceProcAddr),
            b"vkDestroyDevice" => erase!(destroy_device, vk::PFN_vkDestroyDevice),
            b"vkCreateSwapchainKHR" => erase!(create_swapchain, vk::PFN_vkCreateSwapchainKHR),
            b"vkDestroySwapchainKHR" => erase!(destroy_swapchain, vk::PFN_vkDestroySwapchainKHR),
            b"vkQueuePresentKHR" => erase!(queue_present, vk::PFN_vkQueuePresentKHR),
            _ => next,
        }
    }
}

unsafe extern "system" fn instance_proc(handle: vk::Instance, name: *const c_char) -> VoidFn {
    if name.is_null() {
        return None;
    }
    // SAFETY: The loader supplies a valid name and a live or null instance.
    unsafe {
        let bytes = CStr::from_ptr(name).to_bytes();
        match bytes {
            b"vkGetInstanceProcAddr" => erase!(instance_proc, vk::PFN_vkGetInstanceProcAddr),
            b"vkCreateInstance" => erase!(create_instance, vk::PFN_vkCreateInstance),
            b"vkCreateDevice" => erase!(create_device, vk::PFN_vkCreateDevice),
            b"vkDestroyInstance" => erase!(destroy_instance, vk::PFN_vkDestroyInstance),
            b"vkGetDeviceProcAddr" => erase!(device_proc, vk::PFN_vkGetDeviceProcAddr),
            _ => {
                let table = instance(key(handle))?;
                device_override(bytes, (table.query)(handle, name))
            }
        }
    }
}

unsafe extern "system" fn physical_proc(handle: vk::Instance, name: *const c_char) -> VoidFn {
    if name.is_null() {
        return None;
    }
    // SAFETY: No physical device extensions are provided by this layer.
    unsafe { (instance(key(handle))?.physical?)(handle, name) }
}

unsafe extern "system" fn device_proc(handle: vk::Device, name: *const c_char) -> VoidFn {
    if name.is_null() {
        return None;
    }
    // SAFETY: The loader supplies a live device and a NUL-terminated name.
    unsafe {
        let table = device(key(handle))?;
        device_override(CStr::from_ptr(name).to_bytes(), (table.query)(handle, name))
    }
}

unsafe extern "system" fn create_instance(
    info: *const vk::InstanceCreateInfo<'_>,
    allocation: *const vk::AllocationCallbacks<'_>,
    output: *mut vk::Instance,
) -> vk::Result {
    if info.is_null() || output.is_null() {
        return FAILED;
    }
    // SAFETY: Advance this layer's link once. Every argument is passed to the
    // next layer unchanged. Only read the returned instance after VK_SUCCESS.
    unsafe {
        let Some((query, physical)) = loader::instance_link((*info).p_next) else {
            return FAILED;
        };
        let Some(raw) = query(vk::Instance::null(), c"vkCreateInstance".as_ptr()) else {
            return FAILED;
        };
        let create = transmute::<RawFn, vk::PFN_vkCreateInstance>(raw);
        let result = create(info, allocation, output);
        if result == vk::Result::SUCCESS {
            let handle = *output;
            let table = Instance {
                handle,
                query,
                physical,
                active: selected_image(),
            };
            INSTANCES
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .insert(key(handle), table);
        }
        result
    }
}

unsafe extern "system" fn destroy_instance(
    handle: vk::Instance,
    allocation: *const vk::AllocationCallbacks<'_>,
) {
    // SAFETY: Destroy the downstream instance once with the original allocator.
    unsafe {
        let table = INSTANCES
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&key(handle));
        if let Some(table) = table
            && let Some(raw) = (table.query)(handle, c"vkDestroyInstance".as_ptr())
        {
            transmute::<RawFn, vk::PFN_vkDestroyInstance>(raw)(handle, allocation);
        }
    }
}

unsafe extern "system" fn create_device(
    gpu: vk::PhysicalDevice,
    info: *const vk::DeviceCreateInfo<'_>,
    allocation: *const vk::AllocationCallbacks<'_>,
    output: *mut vk::Device,
) -> vk::Result {
    if info.is_null() || output.is_null() {
        return FAILED;
    }
    // SAFETY: The physical device's dispatch key identifies its owning
    // instance. Query each optional entry using the device that enables it.
    unsafe {
        let Some(parent) = instance(key(gpu)) else {
            return FAILED;
        };
        let Some((gipa, query)) = loader::device_link((*info).p_next) else {
            return FAILED;
        };
        let Some(raw) = gipa(parent.handle, c"vkCreateDevice".as_ptr()) else {
            return FAILED;
        };
        let create = transmute::<RawFn, vk::PFN_vkCreateDevice>(raw);
        let result = create(gpu, info, allocation, output);
        if result == vk::Result::SUCCESS {
            let handle = *output;
            let table = Device {
                query,
                present: query(handle, c"vkQueuePresentKHR".as_ptr())
                    .map(|f| transmute::<RawFn, vk::PFN_vkQueuePresentKHR>(f)),
                create: query(handle, c"vkCreateSwapchainKHR".as_ptr())
                    .map(|f| transmute::<RawFn, vk::PFN_vkCreateSwapchainKHR>(f)),
                destroy: query(handle, c"vkDestroySwapchainKHR".as_ptr())
                    .map(|f| transmute::<RawFn, vk::PFN_vkDestroySwapchainKHR>(f)),
                active: parent.active,
            };
            DEVICES
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .insert(key(handle), table);
        }
        result
    }
}

unsafe extern "system" fn destroy_device(
    handle: vk::Device,
    allocation: *const vk::AllocationCallbacks<'_>,
) {
    // SAFETY: The device is live until the downstream destroy call. Vulkan
    // requires the application to finish all concurrent use before destruction.
    unsafe {
        let id = key(handle);
        let table = {
            let mut devices = DEVICES.write().unwrap_or_else(|e| e.into_inner());
            let Some(table) = devices.remove(&id) else {
                return;
            };
            if table.active {
                pacing::release_device(id, !devices.values().any(|d| d.active));
            }
            table
        };
        if let Some(raw) = (table.query)(handle, c"vkDestroyDevice".as_ptr()) {
            transmute::<RawFn, vk::PFN_vkDestroyDevice>(raw)(handle, allocation);
        }
    }
}

unsafe extern "system" fn create_swapchain(
    handle: vk::Device,
    info: *const vk::SwapchainCreateInfoKHR<'_>,
    allocation: *const vk::AllocationCallbacks<'_>,
    output: *mut vk::SwapchainKHR,
) -> vk::Result {
    // SAFETY: Record the size and opaque key only if creation succeeded.
    unsafe {
        let id = key(handle);
        let Some(table) = device(id) else {
            return FAILED;
        };
        let Some(create) = table.create else {
            return vk::Result::ERROR_EXTENSION_NOT_PRESENT;
        };
        let result = create(handle, info, allocation, output);
        if table.active && result == vk::Result::SUCCESS {
            let extent = (*info).image_extent;
            let area = u64::from(extent.width) * u64::from(extent.height);
            pacing::created(id, (*output).as_raw(), (*info).old_swapchain.as_raw(), area);
        }
        result
    }
}

unsafe extern "system" fn destroy_swapchain(
    handle: vk::Device,
    chain: vk::SwapchainKHR,
    allocation: *const vk::AllocationCallbacks<'_>,
) {
    // SAFETY: No use of the swapchain is retained after its destruction.
    unsafe {
        let id = key(handle);
        if let Some(table) = device(id)
            && let Some(destroy) = table.destroy
        {
            if table.active {
                pacing::destroyed(id, chain.as_raw());
            }
            destroy(handle, chain, allocation);
        }
    }
}

unsafe extern "system" fn queue_present(
    queue: vk::Queue,
    info: *const vk::PresentInfoKHR<'_>,
) -> vk::Result {
    // SAFETY: The queue's key identifies its logical device. Vulkan requires
    // a valid array for the duration of the call. Never change the present data,
    // submission order, result array or return code.
    unsafe {
        let id = key(queue);
        let Some(table) = device(id) else {
            return FAILED;
        };
        let Some(present) = table.present else {
            return vk::Result::ERROR_EXTENSION_NOT_PRESENT;
        };
        if table.active
            && let Some(batch) = info.as_ref()
            && batch.swapchain_count > 0
            && !batch.p_swapchains.is_null()
        {
            let chains =
                std::slice::from_raw_parts(batch.p_swapchains, batch.swapchain_count as usize);
            pacing::present(id, chains.iter().map(|s| s.as_raw()));
        }
        present(queue, info)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn optional_commands_are_never_invented() {
        unsafe extern "system" fn unknown() {}
        unsafe {
            assert!(device_override(b"vkQueuePresentKHR", None).is_none());
            assert_eq!(
                device_override(b"unrecognized", Some(unknown)).unwrap() as usize,
                unknown as *const () as usize
            );
            assert!(instance_proc(vk::Instance::null(), c"vkCreateInstance".as_ptr()).is_some());
            assert!(instance_proc(vk::Instance::null(), c"vkNonexistent".as_ptr()).is_none());
            assert!(physical_proc(vk::Instance::null(), c"vkNonexistent".as_ptr()).is_none());
        }
    }
}
