//! What graphics card there is to run a tagger on.

use std::sync::OnceLock;

use eframe::wgpu;

/// A card of its own with this much memory counts as powerful: 5.5 GB, which
/// takes in the cards sold as 6 GB. The largest tagger took up to 3.7 GB of it.
const ROOMY: u64 = 5_632 << 20;

static FOUND: OnceLock<Graphics> = OnceLock::new();

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Graphics {
    /// Whether there is a graphics card. A driver that draws on the processor,
    /// such as Mesa's llvmpipe or Windows' Basic Render Driver, is not one. A
    /// tagger takes it for one where there is nothing else, and then runs many
    /// times slower than on the processor.
    pub card: bool,
    /// Whether there is one that runs even the largest tagger quickly. Graphics
    /// built into a processor do not count, which leaves out every Mac: an M1
    /// Pro took over 3 seconds a picture (`docs/tagger-results.md`).
    pub strong: bool,
}

/// Looks, the first time, which loads the graphics drivers.
fn graphics() -> Graphics {
    *FOUND.get_or_init(|| {
        // Those that a tagger can reach: DirectML goes by DirectX 12, and
        // WebGPU elsewhere by Vulkan or Metal. OpenGL is not among them.
        let backends = if cfg!(windows) {
            wgpu::Backends::DX12
        } else {
            wgpu::Backends::PRIMARY
        };
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = backends;
        let instance = wgpu::Instance::new(descriptor);
        let adapters = pollster::block_on(instance.enumerate_adapters(backends));
        let kind = |adapter: &wgpu::Adapter| adapter.get_info().device_type;
        Graphics {
            card: any_card(adapters.iter().map(kind)),
            strong: adapters
                .iter()
                .any(|adapter| powerful(kind(adapter), memory(adapter))),
        }
    })
}

/// Whether there is a graphics card. The first call looks.
pub fn graphics_card() -> bool {
    graphics().card
}

/// What was found, without waiting for it. `None` while still looking.
pub fn graphics_if_known() -> Option<Graphics> {
    FOUND.get().copied()
}

/// [`graphics_card`] without waiting for it.
pub fn graphics_card_if_known() -> Option<bool> {
    graphics_if_known().map(|graphics| graphics.card)
}

fn any_card(mut adapters: impl Iterator<Item = wgpu::DeviceType>) -> bool {
    adapters.any(|kind| kind != wgpu::DeviceType::Cpu)
}

fn powerful(kind: wgpu::DeviceType, memory: Option<u64>) -> bool {
    kind == wgpu::DeviceType::DiscreteGpu && memory.is_some_and(|bytes| bytes >= ROOMY)
}

/// The memory of a card's own, in bytes. `None` if it cannot be read.
#[cfg(windows)]
fn memory(adapter: &wgpu::Adapter) -> Option<u64> {
    // Safety: the adapter underneath is only asked to describe itself.
    let adapter = unsafe { adapter.as_hal::<wgpu::hal::api::Dx12>() }?;
    let description = unsafe { adapter.raw_adapter().GetDesc2() }.ok()?;
    Some(description.DedicatedVideoMemory as u64)
}

#[cfg(not(any(windows, target_vendor = "apple")))]
fn memory(adapter: &wgpu::Adapter) -> Option<u64> {
    /// `VK_MEMORY_HEAP_DEVICE_LOCAL_BIT`.
    const ON_THE_CARD: u32 = 1;

    // Safety: the adapter underneath is only asked what memory it has.
    let adapter = unsafe { adapter.as_hal::<wgpu::hal::api::Vulkan>() }?;
    let instance = adapter.shared_instance().raw_instance();
    let device = adapter.raw_physical_device();
    let memory = unsafe { instance.get_physical_device_memory_properties(device) };
    memory
        .memory_heaps_as_slice()
        .iter()
        .filter(|heap| heap.flags.as_raw() & ON_THE_CARD != 0)
        .map(|heap| heap.size)
        .max()
}

/// Macs that run a tagger have no card of their own.
#[cfg(target_vendor = "apple")]
fn memory(_: &wgpu::Adapter) -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use eframe::wgpu::DeviceType::{Cpu, DiscreteGpu, IntegratedGpu, Other, VirtualGpu};

    use super::*;

    #[test]
    fn a_driver_that_draws_on_the_processor_is_not_a_graphics_card() {
        assert!(!any_card([].into_iter()));
        assert!(!any_card([Cpu, Cpu].into_iter()));
        for card in [DiscreteGpu, IntegratedGpu, VirtualGpu, Other] {
            assert!(any_card([Cpu, card].into_iter()), "{card:?}");
        }
    }

    #[test]
    fn a_powerful_computer_has_a_card_of_its_own_with_room() {
        let gigabytes = |count: u64| Some(count << 30);
        assert!(powerful(DiscreteGpu, gigabytes(6)));
        assert!(powerful(DiscreteGpu, gigabytes(12)));
        assert!(!powerful(DiscreteGpu, gigabytes(4)));
        assert!(!powerful(DiscreteGpu, None));
        // Shares the computer's memory, however much that is.
        assert!(!powerful(IntegratedGpu, gigabytes(64)));
        assert!(!powerful(Cpu, gigabytes(64)));
    }

    /// What this computer is taken for. Run with `--ignored --nocapture`.
    #[test]
    #[ignore]
    fn what_this_computer_has() {
        println!("{:?}", graphics());
    }
}
