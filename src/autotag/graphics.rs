//! Whether there is a graphics card that a tagger could run on.

use std::sync::OnceLock;

use eframe::wgpu;

static CARD: OnceLock<bool> = OnceLock::new();

/// Whether there is a graphics card. A driver that draws on the processor, such
/// as Mesa's llvmpipe or Windows' Basic Render Driver, is not one. A tagger
/// takes it for one where there is nothing else, and then runs many times
/// slower than on the processor.
///
/// The first call looks, which loads the graphics drivers.
pub fn graphics_card() -> bool {
    *CARD.get_or_init(|| {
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
        any_card(
            adapters
                .iter()
                .map(|adapter| adapter.get_info().device_type),
        )
    })
}

/// What [`graphics_card`] found, without waiting for it. `None` if it has not
/// finished looking.
pub fn graphics_card_if_known() -> Option<bool> {
    CARD.get().copied()
}

fn any_card(mut adapters: impl Iterator<Item = wgpu::DeviceType>) -> bool {
    adapters.any(|kind| kind != wgpu::DeviceType::Cpu)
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
}
