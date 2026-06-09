//! Defines types and probe methods of all supported devices.

#![allow(unused_imports, dead_code)]

use axdriver_base::DeviceType;
#[cfg(feature = "bus-pci")]
use axdriver_pci::{DeviceFunction, DeviceFunctionInfo, PciRoot};

pub use super::dummy::*;
use crate::AxDeviceEnum;
#[cfg(feature = "virtio")]
use crate::virtio::{self, VirtIoDevMeta};

pub trait DriverProbe {
    fn probe_global() -> Option<AxDeviceEnum> {
        None
    }

    #[cfg(bus = "mmio")]
    fn probe_mmio(_mmio_base: usize, _mmio_size: usize) -> Option<AxDeviceEnum> {
        None
    }

    #[cfg(bus = "pci")]
    fn probe_pci(
        _root: &mut PciRoot,
        _bdf: DeviceFunction,
        _dev_info: &DeviceFunctionInfo,
    ) -> Option<AxDeviceEnum> {
        None
    }
}

#[cfg(net_dev = "virtio-net")]
register_net_driver!(
    <virtio::VirtIoNet as VirtIoDevMeta>::Driver,
    <virtio::VirtIoNet as VirtIoDevMeta>::Device
);

#[cfg(block_dev = "virtio-blk")]
register_block_driver!(
    <virtio::VirtIoBlk as VirtIoDevMeta>::Driver,
    <virtio::VirtIoBlk as VirtIoDevMeta>::Device
);

#[cfg(display_dev = "virtio-gpu")]
register_display_driver!(
    <virtio::VirtIoGpu as VirtIoDevMeta>::Driver,
    <virtio::VirtIoGpu as VirtIoDevMeta>::Device
);

#[cfg(input_dev = "virtio-input")]
register_input_driver!(
    <virtio::VirtIoInput as VirtIoDevMeta>::Driver,
    <virtio::VirtIoInput as VirtIoDevMeta>::Device
);

#[cfg(vsock_dev = "virtio-socket")]
register_vsock_driver!(
    <virtio::VirtIoSocket as VirtIoDevMeta>::Driver,
    <virtio::VirtIoSocket as VirtIoDevMeta>::Device
);

cfg_if::cfg_if! {
    if #[cfg(block_dev = "ramdisk")] {
        pub struct RamDiskDriver;
        use axdriver_block::ramdisk_static::RamDisk;
        use core::slice;
        const PHYS_MEM_BASE: usize = 0x8000_0000;
        const RAMDISK_SIZE: usize = 0x8fe0_0000 - 0x8900_0000;
        const KERNEL_OFFSET: usize = 0xffffffc0_0000_0000;
        const BLOCK_SIZE: usize = 512; // 或 4096，看你块设备定义

        const RAMDISK_PA: usize = PHYS_MEM_BASE + 0x900_0000; // 0x8900_0000
        const RAMDISK_VA: usize = RAMDISK_PA + KERNEL_OFFSET;

        fn ramdisk_buf() -> &'static mut [u8] {
            // 对齐检查（非常重要）
            assert!(RAMDISK_VA & (BLOCK_SIZE - 1) == 0);
            assert!(RAMDISK_SIZE % BLOCK_SIZE == 0);

            unsafe {
                slice::from_raw_parts_mut(
                RAMDISK_VA as *mut u8,
                RAMDISK_SIZE,
                )
            }
        }
        register_block_driver!(RamDiskDriver, axdriver_block::ramdisk_static::RamDisk);

        impl DriverProbe for RamDiskDriver {
            fn probe_global() -> Option<AxDeviceEnum> {
                // TODO: format RAM disk
                Some(AxDeviceEnum::from_block(
                    axdriver_block::ramdisk_static::RamDisk::new(ramdisk_buf()),
                ))
            }
        }
    }
}

cfg_if::cfg_if! {
    if #[cfg(block_dev = "sdmmc")] {
        pub struct SdMmcDriver;
        register_block_driver!(SdMmcDriver, axdriver_block::sdmmc::SdMmcDriver);

        impl DriverProbe for SdMmcDriver {
            fn probe_global() -> Option<AxDeviceEnum> {
                let sdmmc = unsafe {
                    axdriver_block::sdmmc::SdMmcDriver::new(
                        axhal::mem::phys_to_virt(axconfig::devices::SDMMC_PADDR.into()).into(),
                    )
                };
                Some(AxDeviceEnum::from_block(sdmmc))
            }
        }
    }
}

cfg_if::cfg_if! {
    if #[cfg(block_dev = "ahci")] {
        pub struct AhciHalImpl;
        impl axdriver_block::ahci::AhciHal for AhciHalImpl {
            fn virt_to_phys(va: usize) -> usize {
                axhal::mem::virt_to_phys(va.into()).as_usize()
            }

            fn current_ms() -> u64 {
                axhal::time::monotonic_time_nanos() / 1_000_000
            }

            fn flush_dcache() {
                #[cfg(target_arch = "loongarch64")]
                unsafe {
                    // LoongArch64: Ensure data cache operations are synchronized for AHCI DMA coherency.
                    core::arch::asm!("dbar 0");
                }
            }
        }

        pub struct AhciDriver;
        register_block_driver!(AhciDriver, axdriver_block::ahci::AhciDriver<AhciHalImpl>);

        impl DriverProbe for AhciDriver {
            fn probe_global() -> Option<AxDeviceEnum> {
                let ahci = unsafe {
                    axdriver_block::ahci::AhciDriver::<AhciHalImpl>::try_new(
                        axhal::mem::phys_to_virt(axconfig::devices::AHCI_PADDR.into()).into(),
                    )?
                };
                Some(AxDeviceEnum::from_block(ahci))
            }
        }
    }
}

cfg_if::cfg_if! {
    if #[cfg(block_dev = "bcm2835-sdhci")]{
        pub struct BcmSdhciDriver;
        register_block_driver!(BcmSdhciDriver, axdriver_block::bcm2835sdhci::SDHCIDriver);

        impl DriverProbe for BcmSdhciDriver {
            fn probe_global() -> Option<AxDeviceEnum> {
                debug!("mmc probe");
                axdriver_block::bcm2835sdhci::SDHCIDriver::try_new()
                    .ok()
                    .map(AxDeviceEnum::from_block)
            }
        }
    }
}

cfg_if::cfg_if! {
    if #[cfg(net_dev = "ixgbe")] {
        use crate::ixgbe::IxgbeHalImpl;
        pub struct IxgbeDriver;
        register_net_driver!(IxgbeDriver, axdriver_net::ixgbe::IxgbeNic<IxgbeHalImpl, 1024, 1>);
        impl DriverProbe for IxgbeDriver {
            #[cfg(bus = "pci")]
            fn probe_pci(
                root: &mut axdriver_pci::PciRoot,
                bdf: axdriver_pci::DeviceFunction,
                dev_info: &axdriver_pci::DeviceFunctionInfo,
            ) -> Option<crate::AxDeviceEnum> {
                use axdriver_net::ixgbe::{INTEL_82599, INTEL_VEND, IxgbeNic};
                if dev_info.vendor_id == INTEL_VEND && dev_info.device_id == INTEL_82599 {
                    // Intel 10Gb Network
                    info!("ixgbe PCI device found at {:?}", bdf);

                    // Initialize the device
                    // These can be changed according to the requirments specified in the ixgbe init
                    // function.
                    const QN: u16 = 1;
                    const QS: usize = 1024;
                    let bar_info = root.bar_info(bdf, 0).unwrap();
                    match bar_info {
                        axdriver_pci::BarInfo::Memory { address, size, .. } => {
                            let ixgbe_nic = IxgbeNic::<IxgbeHalImpl, QS, QN>::init(
                                axhal::mem::phys_to_virt((address as usize).into()).into(),
                                size as usize,
                            )
                            .expect("failed to initialize ixgbe device");
                            return Some(AxDeviceEnum::from_net(ixgbe_nic));
                        }
                        axdriver_pci::BarInfo::IO { .. } => {
                            error!("ixgbe: BAR0 is of I/O type");
                            return None;
                        }
                    }
                }
                None
            }
        }
    }
}

cfg_if::cfg_if! {
    if #[cfg(net_dev = "fxmac")]{
        use axalloc::{UsageKind, global_allocator};
        use axhal::mem::PAGE_SIZE_4K;

        #[crate_interface::impl_interface]
        impl axdriver_net::fxmac::KernelFunc for FXmacDriver {
            fn virt_to_phys(addr: usize) -> usize {
                axhal::mem::virt_to_phys(addr.into()).into()
            }

            fn phys_to_virt(addr: usize) -> usize {
                axhal::mem::phys_to_virt(addr.into()).into()
            }

            fn dma_alloc_coherent(pages: usize) -> (usize, usize) {
                let Ok(vaddr) = global_allocator().alloc_pages(pages, PAGE_SIZE_4K, UsageKind::Dma)
                else {
                    error!("failed to alloc pages");
                    return (0, 0);
                };
                let paddr = axhal::mem::virt_to_phys((vaddr).into());
                debug!("alloc pages @ vaddr={:#x}, paddr={:#x}", vaddr, paddr);
                (vaddr, paddr.as_usize())
            }

            fn dma_free_coherent(vaddr: usize, pages: usize) {
                global_allocator().dealloc_pages(vaddr, pages, UsageKind::Dma);
            }

            fn dma_request_irq(_irq: usize, _handler: fn()) {
                warn!("unimplemented dma_request_irq for fxmax");
            }
        }

        register_net_driver!(FXmacDriver, axdriver_net::fxmac::FXmacNic);

        pub struct FXmacDriver;
        impl DriverProbe for FXmacDriver {
            fn probe_global() -> Option<AxDeviceEnum> {
                info!("fxmac for phytiumpi probe global");
                axdriver_net::fxmac::FXmacNic::init(0)
                    .ok()
                    .map(AxDeviceEnum::from_net)
            }
        }
    }
}

cfg_if::cfg_if! {
    if #[cfg(block_dev = "cvsd")] {
        use core::mem::size_of;

        use axalloc::{UsageKind, global_allocator};
        use axdriver_base::{BaseDriverOps, DevError, DevResult};
        use axdriver_block::BlockDriverOps;
        use axhal::mem::{phys_to_virt, virt_to_phys};
        use sg200x_bsp::sdmmc::{Adma2Desc, CmdError, Sdmmc};
        use super::mbr::MbrPartitionDev;

        const CVSD_BLOCK_SIZE: usize = 512;
        const CVSD_DMA_BUF_SIZE: usize = 1024 * 1024;
        const CVSD_DMA_ALIGN: usize = 4096;
        // 1MB / 64KB-per-desc = 16 transfer descriptors + 1 end descriptor.
        const CVSD_ADMA2_DESC_COUNT: usize = 20;
        const CVSD_ADMA2_TABLE_SIZE: usize = CVSD_ADMA2_DESC_COUNT * size_of::<Adma2Desc>();
        const CVSD_ADMA2_DEFAULT_ENABLED: bool = true;
        /// ADMA2 探针和 PIO 数据一致后，允许运行期大块读走 ADMA2。
        const CVSD_ADMA2_ENABLE_AFTER_PROBE: bool = true;
        const CVSD_SDMA_DEFAULT_ENABLED: bool = false;
        const CVSD_DMA_PROBE_ON_INIT: bool = true;
        const CVSD_DMA_PROBE_BLOCK_ID: u32 = 0;
        const CVSD_DMA_PROBE_BLOCKS: usize = 8;
        /// 启动阶段 MBR/分区表等小读走 PIO，避免 DMA 未完成导致卡死。
        const CVSD_DMA_MIN_BYTES: usize = 4096;

        pub struct CvsdDriver {
            sdmmc: Sdmmc,
            dma_buf: DmaRegion,
            adma_table: DmaRegion,
            adma2_enabled: bool,
            sdma_enabled: bool,
        }

        unsafe impl Send for CvsdDriver {}
        unsafe impl Sync for CvsdDriver {}

        impl CvsdDriver {
            fn new(sdmmc: usize, syscon: usize) -> DevResult<Self> {
                warn!("cvsd: initializing @ {sdmmc:#x}");
                let sdmmc = unsafe { Sdmmc::from_base_addresses(sdmmc, syscon) };
                sdmmc.init().map_err(map_cvsd_error)?;
                sdmmc.clk_en(true);
                let dma_buf = alloc_cvsd_dma(CVSD_DMA_BUF_SIZE, CVSD_DMA_ALIGN, "data")?;
                let adma_table = alloc_cvsd_dma(CVSD_ADMA2_TABLE_SIZE, CVSD_DMA_ALIGN, "adma2")?;

                let mut adma2_enabled = CVSD_ADMA2_DEFAULT_ENABLED;
                if CVSD_DMA_PROBE_ON_INIT && CVSD_ADMA2_DEFAULT_ENABLED {
                    // SAFETY: probe runs during single-threaded driver initialization and uses
                    // DMA pages that are owned by this driver. The first half is ADMA output;
                    // the second half is a PIO reference read of the same blocks.
                    let (probe_slice, compare_slice, probe_paddr, probe_adma, probe_adma_paddr) = unsafe {
                        let dma_ptr = dma_buf.cpu_addr.as_ptr();
                        let probe_len = CVSD_DMA_PROBE_BLOCKS * CVSD_BLOCK_SIZE;
                        let probe_slice = core::slice::from_raw_parts_mut(dma_ptr, probe_len);
                        let compare_slice =
                            core::slice::from_raw_parts_mut(dma_ptr.add(probe_len), probe_len);
                        let probe_paddr = dma_buf.paddr;
                        let adma_ptr = adma_table.cpu_addr.as_ptr().cast::<Adma2Desc>();
                        let probe_adma = core::slice::from_raw_parts_mut(
                            adma_ptr,
                            CVSD_ADMA2_DESC_COUNT,
                        );
                        let probe_adma_paddr = adma_table.paddr;
                        (probe_slice, compare_slice, probe_paddr, probe_adma, probe_adma_paddr)
                    };
                    let probe_res = sdmmc.probe_adma2_read_once(
                        CVSD_DMA_PROBE_BLOCK_ID,
                        probe_slice,
                        probe_paddr,
                        probe_adma,
                        probe_adma_paddr,
                    );
                    if let Err(err) = probe_res {
                        warn!(
                            "cvsd: ADMA2 probe failed err={:?}; disabling ADMA2 before mount",
                            err
                        );
                        adma2_enabled = false;
                    } else if let Err(err) =
                        verify_adma2_probe_data(&sdmmc, probe_slice, compare_slice)
                    {
                        warn!(
                            "cvsd: ADMA2 probe data verification failed err={:?}; disabling ADMA2 before mount",
                            err
                        );
                        adma2_enabled = false;
                    } else if !CVSD_ADMA2_ENABLE_AFTER_PROBE {
                        warn!(
                            "cvsd: ADMA2 probe verified, but runtime ADMA2 is disabled until cache invalidate is implemented"
                        );
                        adma2_enabled = false;
                    }
                }
                warn!(
                    "cvsd: init ok; adma2_enabled={} sdma_default_enabled={} dma_probe_on_init={}",
                    adma2_enabled, CVSD_SDMA_DEFAULT_ENABLED, CVSD_DMA_PROBE_ON_INIT
                );
                Ok(Self {
                    sdmmc,
                    dma_buf,
                    adma_table,
                    adma2_enabled,
                    sdma_enabled: CVSD_SDMA_DEFAULT_ENABLED,
                })
            }

            fn read_pio(&self, block_id: u64, buf: &mut [u8]) -> DevResult {
                for (i, block) in buf.chunks_exact_mut(CVSD_BLOCK_SIZE).enumerate() {
                    self.sdmmc
                        .read_block(block_id as u32 + i as u32, block)
                        .map_err(map_cvsd_error)?;
                }
                Ok(())
            }
        }

        impl BaseDriverOps for CvsdDriver {
            fn device_type(&self) -> DeviceType {
                DeviceType::Block
            }

            fn device_name(&self) -> &str {
                "cvsd"
            }
        }

        impl BlockDriverOps for CvsdDriver {
            fn num_blocks(&self) -> u64 {
                // Capacity is not exposed by sg200x-bsp yet; keep the previous fake 32G value.
                67_108_864
            }

            fn block_size(&self) -> usize {
                CVSD_BLOCK_SIZE
            }

            fn read_block(&mut self, block_id: u64, buf: &mut [u8]) -> DevResult {
                if buf.len() % CVSD_BLOCK_SIZE != 0 {
                    return Err(DevError::InvalidParam);
                }
                if buf.len() < CVSD_DMA_MIN_BYTES {
                    return self.read_pio(block_id, buf);
                }
                if !self.adma2_enabled && !self.sdma_enabled {
                    return self.read_pio(block_id, buf);
                }

                let mut done_blocks = 0usize;
                for dst in buf.chunks_mut(CVSD_DMA_BUF_SIZE) {
                    let blocks = dst.len() / CVSD_BLOCK_SIZE;
                    let lba = block_id as u32 + done_blocks as u32;
                    if dst.len() < CVSD_DMA_MIN_BYTES || (!self.adma2_enabled && !self.sdma_enabled) {
                        self.read_pio(block_id + done_blocks as u64, dst)?;
                        done_blocks += blocks;
                        continue;
                    }

                    // SAFETY: block layer serializes access to a single block device.
                    let (dma_slice, dma_paddr, adma_table, adma_paddr) = unsafe {
                        let dma_ptr = self.dma_buf.cpu_addr.as_ptr();
                        let dma_slice = core::slice::from_raw_parts_mut(dma_ptr, dst.len());
                        let dma_paddr = self.dma_buf.paddr;
                        let adma_ptr = self.adma_table.cpu_addr.as_ptr().cast::<Adma2Desc>();
                        let adma_table = core::slice::from_raw_parts_mut(
                            adma_ptr,
                            CVSD_ADMA2_DESC_COUNT,
                        );
                        let adma_paddr = self.adma_table.paddr;
                        (dma_slice, dma_paddr, adma_table, adma_paddr)
                    };

                    let mut dma_done = false;
                    if self.adma2_enabled {
                        match self.sdmmc.read_block_adma2(
                            lba,
                            dma_slice,
                            dma_paddr,
                            adma_table,
                            adma_paddr,
                        ) {
                            Ok(()) => {
                                dst.copy_from_slice(dma_slice);
                                dma_done = true;
                            }
                            Err(err) => {
                                warn!(
                                    "cvsd ADMA2 read failed at lba={} blocks={} err={:?}; disabling ADMA2",
                                    lba, blocks, err
                                );
                                self.adma2_enabled = false;
                            }
                        }
                    }

                    if !dma_done && self.sdma_enabled {
                        match self.sdmmc.read_block_sdma(lba, dma_slice, dma_paddr) {
                            Ok(()) => {
                                dst.copy_from_slice(dma_slice);
                                dma_done = true;
                            }
                            Err(err) => {
                                warn!(
                                    "cvsd SDMA read failed at lba={} blocks={} err={:?}; disabling SDMA",
                                    lba, blocks, err
                                );
                                self.sdma_enabled = false;
                            }
                        }
                    }

                    if !dma_done {
                        self.read_pio(block_id + done_blocks as u64, dst)?;
                    }
                    done_blocks += blocks;
                }
                Ok(())
            }

            fn write_block(&mut self, block_id: u64, buf: &[u8]) -> DevResult {
                if buf.len() % CVSD_BLOCK_SIZE != 0 {
                    return Err(DevError::InvalidParam);
                }
                for (i, block) in buf.chunks_exact(CVSD_BLOCK_SIZE).enumerate() {
                    self.sdmmc
                        .write_block(block_id as u32 + i as u32, block)
                        .map_err(map_cvsd_error)?;
                }
                Ok(())
            }

            fn flush(&mut self) -> DevResult {
                Ok(())
            }
        }

        fn map_cvsd_error(err: CmdError) -> DevError {
            match err {
                CmdError::Unsupported => DevError::Unsupported,
                CmdError::InvalidParam => DevError::InvalidParam,
                _ => DevError::Io,
            }
        }

        fn verify_adma2_probe_data(
            sdmmc: &Sdmmc,
            adma_data: &[u8],
            pio_data: &mut [u8],
        ) -> DevResult {
            for (i, block) in pio_data.chunks_exact_mut(CVSD_BLOCK_SIZE).enumerate() {
                sdmmc
                    .read_block(CVSD_DMA_PROBE_BLOCK_ID + i as u32, block)
                    .map_err(map_cvsd_error)?;
            }

            if let Some((idx, (adma, pio))) = adma_data
                .iter()
                .zip(pio_data.iter())
                .enumerate()
                .find(|(_, (adma, pio))| adma != pio)
            {
                warn!(
                    "cvsd: ADMA2 probe data mismatch at byte={} adma={:#x} pio={:#x}",
                    idx, adma, pio
                );
                return Err(DevError::Io);
            }

            warn!(
                "cvsd: ADMA2 probe data verified against PIO ({} bytes)",
                adma_data.len()
            );
            Ok(())
        }

        struct DmaRegion {
            cpu_addr: core::ptr::NonNull<u8>,
            paddr: u32,
            size: usize,
        }

        fn alloc_cvsd_dma(size: usize, align: usize, name: &str) -> DevResult<DmaRegion> {
            let pages = size.div_ceil(4096);
            let vaddr = global_allocator()
                .alloc_pages(pages, align, UsageKind::Dma)
                .map_err(|_| DevError::NoMemory)?;
            let paddr = virt_to_phys(vaddr.into()).as_usize();
            if paddr > u32::MAX as usize {
                return Err(DevError::InvalidParam);
            }

            // SAFETY: this region was just allocated and is owned by the CVSD driver.
            unsafe {
                core::slice::from_raw_parts_mut(vaddr as *mut u8, pages * 4096).fill(0);
            }
            warn!(
                "cvsd: dma {} region cpu={:#x} phys={:#x} size={:#x} pages={} align={:#x}",
                name,
                vaddr,
                paddr,
                size,
                pages,
                align
            );
            Ok(DmaRegion {
                cpu_addr: core::ptr::NonNull::new(vaddr as *mut u8).ok_or(DevError::NoMemory)?,
                paddr: paddr as u32,
                size,
            })
        }

        pub struct CvsdMmc;
        register_block_driver!(CvsdMmc, MbrPartitionDev<CvsdDriver>);

        impl DriverProbe for CvsdMmc {
            fn probe_global() -> Option<AxDeviceEnum> {
                //let root = axconfig::devices::ROOT_PARTITION_NAME.parse().unwrap();
                warn!(
                    "Probe CV SD Bootable Part @ {:#x}",
                    axconfig::devices::CVSD_PADDR
                );

                let sdmmc = CvsdDriver::new(
                    phys_to_virt(axconfig::devices::CVSD_PADDR.into()).into(),
                    phys_to_virt(axconfig::devices::SYSCON_PADDR.into()).into(),
                    ).expect("CVSD init failed");
                MbrPartitionDev::new(sdmmc).ok().map(AxDeviceEnum::from_block)
            }
        }
    }
}
