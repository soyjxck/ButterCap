//! Loader interface v2. Minimal Rust declarations for the public ABI documented in
//! https://github.com/KhronosGroup/Vulkan-Headers/blob/main/include/vulkan/vk_layer.h
//! All pointers are borrowed from the Vulkan loader for the current callback.

use ash::vk;
use std::ffi::c_void;

type Gipa = vk::PFN_vkGetInstanceProcAddr;
type Gdpa = vk::PFN_vkGetDeviceProcAddr;
// The physical-device extension query has the same signature as GIPA.
pub(super) type Physical = Gipa;

#[repr(C)]
pub struct Negotiation {
    kind: u32,
    next: *mut c_void,
    version: u32,
    instance: Option<Gipa>,
    device: Option<Gdpa>,
    physical: Option<Physical>,
}

/// # Safety
/// Called by the Vulkan loader with its writable version negotiation record.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn vkNegotiateLoaderLayerInterfaceVersion(
    info: *mut Negotiation,
) -> vk::Result {
    // SAFETY: Inspect the prefix before writing fields introduced with v2.
    if info.is_null() || unsafe { (*info).kind != 1 || (*info).version < 2 } {
        return vk::Result::ERROR_INITIALIZATION_FAILED;
    }
    // SAFETY: A v2 or later loader provides space for all of these fields.
    unsafe {
        (*info).version = 2;
        (*info).instance = Some(super::instance_proc);
        (*info).device = Some(super::device_proc);
        (*info).physical = Some(super::physical_proc);
    }
    vk::Result::SUCCESS
}

#[repr(C)]
struct Header {
    kind: vk::StructureType,
    next: *const c_void,
}

// Both loader create-info structures start with the same fields. Only the
// VK_LAYER_LINK_INFO variant of their union is ever accessed here.
#[repr(C)]
struct LayerInfo<T> {
    header: Header,
    function: u32,
    link: *mut Link<T>,
}

#[repr(C)]
struct Link<T> {
    next: *mut Link<T>,
    instance: Option<Gipa>,
    other: Option<T>,
}

unsafe fn advance<T: Copy>(
    mut node: *const c_void,
    expected: vk::StructureType,
) -> Option<(Gipa, Option<T>)> {
    // SAFETY: The pNext chain is supplied by the loader. Inspect only the
    // common prefix until both sType and the union discriminant match. The
    // loader gives this layer exclusive use of its link during creation.
    unsafe {
        while !node.is_null() {
            let header = node.cast::<Header>();
            if (*header).kind == expected {
                let layer = node.cast::<LayerInfo<T>>().cast_mut();
                if (*layer).function == 0 {
                    let link = (*layer).link.as_ref()?;
                    let result = (link.instance?, link.other);
                    (*layer).link = link.next;
                    return Some(result);
                }
            }
            node = (*header).next;
        }
    }
    None
}

pub(super) unsafe fn instance_link(node: *const c_void) -> Option<(Gipa, Option<Physical>)> {
    // SAFETY: VkLayerInstanceLink ends in a physical-device query function.
    unsafe { advance(node, vk::StructureType::LOADER_INSTANCE_CREATE_INFO) }
}

pub(super) unsafe fn device_link(node: *const c_void) -> Option<(Gipa, Gdpa)> {
    // SAFETY: VkLayerDeviceLink ends in a device query function.
    let (instance, device) =
        unsafe { advance(node, vk::StructureType::LOADER_DEVICE_CREATE_INFO) }?;
    Some((instance, device?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr;

    #[test]
    fn negotiation_fails_cleanly_or_selects_interface_two() {
        let mut record = Negotiation {
            kind: 1,
            next: ptr::null_mut(),
            version: 1,
            instance: None,
            device: None,
            physical: None,
        };
        unsafe {
            assert!(vkNegotiateLoaderLayerInterfaceVersion(ptr::null_mut()) != vk::Result::SUCCESS);
            assert!(vkNegotiateLoaderLayerInterfaceVersion(&mut record) != vk::Result::SUCCESS);
            assert!(record.instance.is_none());
            record.version = 9;
            assert!(vkNegotiateLoaderLayerInterfaceVersion(&mut record) == vk::Result::SUCCESS);
            assert_eq!(record.version, 2);
            assert!(
                record.instance.is_some() && record.device.is_some() && record.physical.is_some()
            );
        }
    }

    #[test]
    fn advance_only_the_matching_loader_link() {
        let mut link = Link::<Gdpa> {
            next: ptr::null_mut(),
            instance: Some(crate::instance_proc),
            other: Some(crate::device_proc),
        };
        let mut chain = LayerInfo {
            header: Header {
                kind: vk::StructureType::LOADER_DEVICE_CREATE_INFO,
                next: ptr::null(),
            },
            function: 0,
            link: &mut link,
        };
        let start = Header {
            kind: vk::StructureType::APPLICATION_INFO,
            next: ptr::from_mut(&mut chain).cast(),
        };
        unsafe {
            let node = ptr::from_ref(&start).cast();
            assert!(instance_link(node).is_none());
            assert!(device_link(node).is_some());
            assert!(device_link(node).is_none());
            assert!(chain.link.is_null());
        }
    }
}
