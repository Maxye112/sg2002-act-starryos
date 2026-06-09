//! Ion 堆管理

use alloc::{collections::BTreeMap, sync::Arc};
use core::{alloc::Layout, ptr::NonNull};

use axdma::{self, BusAddr, DMAInfo};
use axhal::mem::phys_to_virt;
use axsync::Mutex;
use memory_addr::{PAGE_SIZE_4K, PhysAddr};

use super::{
    error::{IonError, IonResult},
    types::{IonBuffer, IonFlags, IonHeapType},
};

const ION_CARVEOUT_BASE: usize = axconfig::plat::ION_CARVEOUT_BASE;
const ION_CARVEOUT_SIZE: usize = axconfig::plat::ION_CARVEOUT_SIZE;

static CARVEOUT_ALLOCATOR: Mutex<CarveoutAllocator> =
    Mutex::new(CarveoutAllocator::new(ION_CARVEOUT_BASE, ION_CARVEOUT_SIZE));

#[derive(Debug)]
struct CarveoutAllocator {
    base: usize,
    size: usize,
    free_ranges: BTreeMap<usize, usize>,
    initialized: bool,
}

impl CarveoutAllocator {
    const fn new(base: usize, size: usize) -> Self {
        Self {
            base,
            size,
            free_ranges: BTreeMap::new(),
            initialized: false,
        }
    }

    fn init_once(&mut self) {
        if !self.initialized {
            if self.size > 0 {
                self.free_ranges.insert(self.base, self.size);
            }
            self.initialized = true;
        }
    }

    fn alloc(&mut self, size: usize, align: usize) -> IonResult<(usize, usize)> {
        self.init_once();
        if self.size == 0 {
            return Err(IonError::NoMemory);
        }

        let alloc_size = align_up(size, PAGE_SIZE_4K).ok_or(IonError::InvalidArg)?;
        let align = align.max(PAGE_SIZE_4K);

        let candidate = self.free_ranges.iter().find_map(|(&start, &range_size)| {
            let aligned_start = align_up(start, align)?;
            let end = start.checked_add(range_size)?;
            let alloc_end = aligned_start.checked_add(alloc_size)?;
            (alloc_end <= end).then_some((start, range_size, aligned_start, alloc_end))
        });

        let (range_start, range_size, alloc_start, alloc_end) =
            candidate.ok_or(IonError::NoMemory)?;
        let range_end = range_start
            .checked_add(range_size)
            .ok_or(IonError::InvalidArg)?;

        self.free_ranges.remove(&range_start);
        if range_start < alloc_start {
            self.free_ranges
                .insert(range_start, alloc_start - range_start);
        }
        if alloc_end < range_end {
            self.free_ranges.insert(alloc_end, range_end - alloc_end);
        }

        Ok((alloc_start, alloc_size))
    }

    fn free(&mut self, paddr: usize, size: usize) -> IonResult<()> {
        self.init_once();
        if size == 0 {
            return Ok(());
        }

        let end = paddr.checked_add(size).ok_or(IonError::InvalidArg)?;
        let carveout_end = self
            .base
            .checked_add(self.size)
            .ok_or(IonError::InvalidArg)?;
        if paddr < self.base || end > carveout_end {
            return Err(IonError::InvalidArg);
        }

        let mut new_start = paddr;
        let mut new_end = end;

        if let Some((&prev_start, &prev_size)) = self.free_ranges.range(..=paddr).next_back() {
            let prev_end = prev_start
                .checked_add(prev_size)
                .ok_or(IonError::InvalidArg)?;
            if prev_end > paddr {
                return Err(IonError::InvalidArg);
            }
            if prev_end == paddr {
                new_start = prev_start;
                self.free_ranges.remove(&prev_start);
            }
        }

        if let Some((&next_start, &next_size)) = self.free_ranges.range(end..).next() {
            if next_start < end {
                return Err(IonError::InvalidArg);
            }
            if next_start == end {
                new_end = next_start
                    .checked_add(next_size)
                    .ok_or(IonError::InvalidArg)?;
                self.free_ranges.remove(&next_start);
            }
        }

        self.free_ranges.insert(new_start, new_end - new_start);
        Ok(())
    }
}

/// Ion 堆管理器
pub struct IonHeapManager;

impl IonHeapManager {
    /// 创建新的堆管理器
    pub const fn new() -> Self {
        Self
    }

    /// Returns whether the physical range belongs to the reserved carveout.
    pub fn is_carveout_range(paddr: usize, size: usize) -> bool {
        let Some(end) = paddr.checked_add(size) else {
            return false;
        };
        let Some(carveout_end) = ION_CARVEOUT_BASE.checked_add(ION_CARVEOUT_SIZE) else {
            return false;
        };
        paddr >= ION_CARVEOUT_BASE && end <= carveout_end
    }

    /// 从指定堆分配缓冲区
    pub fn alloc_buffer(
        &self,
        size: usize,
        align: usize,
        heap_type: IonHeapType,
        flags: IonFlags,
    ) -> IonResult<Arc<IonBuffer>> {
        debug!(
            "Allocating Ion buffer: size={}, align={}, heap_type={:?}, flags={:?}",
            size, align, heap_type, flags
        );

        // 校验参数
        if size == 0 {
            return Err(IonError::InvalidArg);
        }

        let (dma_info, alloc_size) = match heap_type {
            IonHeapType::System => {
                // 系统堆使用普通的 DMA 内存
                self.alloc_dma_buffer(size, align)?
            }
            IonHeapType::DmaCoherent => {
                // DMA coherent 堆
                self.alloc_dma_buffer(size, align)?
            }
            IonHeapType::Carveout => self.alloc_carveout_buffer(size, align)?,
        };

        let buffer = Arc::new(IonBuffer::new(
            dma_info,
            alloc_size.min(size),
            alloc_size,
            heap_type,
            flags,
        ));
        debug!(
            "Allocated Ion buffer with handle: {:?}, heap_type={:?}, paddr=0x{:x}, alloc_size={}, \
             in_carveout={}",
            buffer.handle,
            heap_type,
            buffer.dma_info.bus_addr.as_u64(),
            alloc_size,
            Self::is_carveout_range(buffer.dma_info.bus_addr.as_u64() as usize, alloc_size)
        );

        Ok(buffer)
    }

    /// 释放缓冲区
    pub fn free_buffer(&self, buffer: Arc<IonBuffer>) -> IonResult<()> {
        debug!("Freeing Ion buffer with handle: {:?}", buffer.handle);

        // 检查引用计数
        if buffer.ref_count() > 1 {
            warn!(
                "Freeing buffer with ref_count > 1: {}, handle: {:?}",
                buffer.ref_count(),
                buffer.handle
            );
        }

        match buffer.heap_type {
            IonHeapType::Carveout => {
                let paddr = buffer.dma_info.bus_addr.as_u64() as usize;
                CARVEOUT_ALLOCATOR.lock().free(paddr, buffer.alloc_size)?;
            }
            IonHeapType::System | IonHeapType::DmaCoherent => {
                let layout = Layout::from_size_align(buffer.alloc_size, 1)
                    .map_err(|_| IonError::InvalidArg)?;
                unsafe {
                    axdma::dealloc_coherent(buffer.dma_info, layout);
                }
            }
        }

        debug!("Ion buffer freed successfully");
        Ok(())
    }

    /// 分配 DMA 内存
    fn alloc_dma_buffer(&self, size: usize, align: usize) -> IonResult<(DMAInfo, usize)> {
        let alloc_size = align_up(size, PAGE_SIZE_4K).ok_or(IonError::InvalidArg)?;
        let layout = Layout::from_size_align(alloc_size, align.max(PAGE_SIZE_4K))
            .map_err(|_| IonError::InvalidArg)?;

        unsafe {
            axdma::alloc_coherent(layout)
                .map(|info| (info, alloc_size))
                .map_err(|_| IonError::NoMemory)
        }
    }

    fn alloc_carveout_buffer(&self, size: usize, align: usize) -> IonResult<(DMAInfo, usize)> {
        let (paddr, alloc_size) = CARVEOUT_ALLOCATOR.lock().alloc(size, align)?;
        let vaddr = phys_to_virt(PhysAddr::from(paddr));
        let cpu_addr = NonNull::new(vaddr.as_usize() as *mut u8).ok_or(IonError::InvalidArg)?;
        Ok((
            DMAInfo {
                cpu_addr,
                bus_addr: BusAddr::from(paddr as u64),
            },
            alloc_size,
        ))
    }
}

fn align_up(value: usize, align: usize) -> Option<usize> {
    if !align.is_power_of_two() {
        return None;
    }
    Some((value + align - 1) & !(align - 1))
}
