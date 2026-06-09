//! # CV1811 SD 卡驱动库
//!
//! 本库提供了 CV1811 芯片 SD 卡控制器的驱动实现。
//! 支持 SD 卡的初始化、块读取和块写入操作。
//!
//! ## 功能特性
//! - SD 卡检测和初始化
//! - 单块读取 (CMD17)
//! - 单块写入 (CMD24)
//! - SDMA 多块读取
//! - 支持 1.8V/3.0V/3.3V 电压切换
//! - 支持 4 位总线宽度
//!
//! ## 使用示例
//!
//! ```rust,ignore
//! use sg200x_bsp::sdmmc::{Sdmmc, PowerLevel};
//!
//! // 创建 SDMMC 驱动实例
//! let mut sdmmc = unsafe { Sdmmc::new() };
//!
//! // 初始化 SD 卡
//! sdmmc.init()?;
//!
//! // 读取块
//! let mut buf = [0u8; 512];
//! sdmmc.read_block(0, &mut buf)?;
//!
//! // 写入块
//! sdmmc.write_block(0, &buf)?;
//! ```

mod consts;
mod utils;

use consts::*;
pub use consts::{
    Adma2Desc, CmdError, CommandType, PowerLevel, ResponseType, SD_DRIVER_BASE, SdmmcRegisters,
    TOP_BASE,
};
use tock_registers::interfaces::{ReadWriteable, Readable, Writeable};
use utils::{delay, delay_long, delay_short};

use crate::pinmux::{
    DriveStrength, FMUX_SD0_CLK, FMUX_SD0_CMD, FMUX_SD0_D0, FMUX_SD0_D1, FMUX_SD0_D2, FMUX_SD0_D3,
    IoConfig, Pinmux,
};

extern crate alloc;

const SDMMC_CLEAR_ALL_INTERRUPTS: u32 = 0xF3FF_FFFF;
const SD_CMD6_SWITCH_STATUS_LEN: usize = 64;
const SD_CMD6_SWITCH_MODE0_ARG: u32 = 0x00ff_ffff;
const SD_CMD6_SWITCH_HIGH_SPEED_ARG: u32 = 0x80ff_fff1;
const SD_CMD6_SWITCH_SDR50_ARG: u32 = 0x80ff_fff2;
const SD_SCR_LEN: usize = 8;
const SD_TUNING_BLOCK_LEN: usize = 64;
const SD_DEFAULT_SPEED_DIVIDER: u8 = 4;
// On CV181x the base clock is typically 200 MHz, so divider=2 gives 50 MHz SD clock.
const SD_HIGH_SPEED_DIVIDER: u8 = 2;
const UHS_SDR50_BUS_SPEED: u8 = 2;
const SD_MODE_UHS_SDR50: u8 = 0x04;
const TUNE_MAX_PHCODE: usize = 128;
const TAP_WINDOW_THLD: u16 = 20;
const MAX_TUNING_CMD_RETRY_COUNT: u32 = 50;
const CV181X_MSHC_DS_HS_BITS: u32 = (1 << 1) | (1 << 8) | (1 << 9);
const CV181X_PHY_TX_RX_DLY_DS_HS: u32 = 0x0100_0100;
const CV181X_PHY_CONFIG_DS_HS: u32 = 1;
const TUNING_BLK_PATTERN_4BIT: [u8; SD_TUNING_BLOCK_LEN] = [
    0xff, 0x0f, 0xff, 0x00, 0xff, 0xcc, 0xc3, 0xcc, 0xc3, 0x3c, 0xcc, 0xff, 0xfe, 0xff, 0xfe,
    0xef, 0xff, 0xdf, 0xff, 0xdd, 0xff, 0xfb, 0xff, 0xfb, 0xbf, 0xff, 0x7f, 0xff, 0x77, 0xf7,
    0xbd, 0xef, 0xff, 0xf0, 0xff, 0xf0, 0x0f, 0xfc, 0xcc, 0x3c, 0xcc, 0x33, 0xcc, 0xcf, 0xff,
    0xef, 0xff, 0xee, 0xff, 0xfd, 0xff, 0xfd, 0xdf, 0xff, 0xbf, 0xff, 0xbb, 0xff, 0xf7, 0xff,
    0xf7, 0x7f, 0x7b, 0xde,
];
const DMA_XFER_INT_MASK: u32 = (1 << 25)  // ADMA_ERR
    | (1 << 24)  // AUTO_CMD_ERR
    | (1 << 22)  // DAT_ENDBIT_ERR
    | (1 << 21)  // DAT_CRC_ERR
    | (1 << 20)  // DAT_TOUT_ERR
    | (1 << 16)  // CMD_TOUT_ERR
    | (1 << 15)  // ERR_INT
    | (1 << 3)   // DMA_INT
    | (1 << 1)   // XFER_CMPL
    | (1 << 0); // CMD_CMPL

/// SDMMC 驱动结构体
///
/// 提供对 SD 卡控制器的访问接口
pub struct Sdmmc {
    /// SDMMC 寄存器组引用
    regs: &'static SdmmcRegisters,
    /// TOP 寄存器组引用
    top_regs: &'static TopRegisters,
    /// Pinmux 驱动 (可选)
    pinmux: Option<Pinmux>,
}

impl Sdmmc {
    /// 创建新的 SDMMC 驱动实例
    ///
    /// # Safety
    ///
    /// 调用者必须确保:
    /// - 寄存器地址有效且可访问
    /// - 不会创建多个实例导致数据竞争
    pub unsafe fn new() -> Self {
        unsafe {
            Self {
                regs: &*(SD_DRIVER_BASE as *const SdmmcRegisters),
                top_regs: &*(TOP_BASE as *const TopRegisters),
                pinmux: Some(Pinmux::new()),
            }
        }
    }

    /// 从指定基地址创建 SDMMC 驱动实例
    ///
    /// # Safety
    ///
    /// 调用者必须确保所有基地址有效且可访问
    pub unsafe fn from_base_addresses(sd_base: usize, top_base: usize) -> Self {
        unsafe {
            Self {
                regs: &*(sd_base as *const SdmmcRegisters),
                top_regs: &*(top_base as *const TopRegisters),
                pinmux: None,
            }
        }
    }

    /// 设置 Pinmux 驱动
    pub fn set_pinmux(&mut self, pinmux: Pinmux) {
        self.pinmux = Some(pinmux);
    }

    /// 检测 SD 卡是否已插入
    pub fn is_card_inserted(&self) -> bool {
        self.regs.present_state.is_set(PRESENT_STATE::CARD_INSERTED)
    }

    /// 打印 SDMMC 能力寄存器，便于板上确认 DMA/HS 支持情况。
    pub fn dump_capabilities(&self) {
        let cap1 = self.regs.capabilities1.extract();
        let cap2 = self.regs.capabilities2.extract();
        let host = self.regs.host_ctl1_pwr_bg_wup.extract();
        let clk = self.regs.clk_ctl.extract();

        log::warn!(
            "sdmmc caps: cap1={:#x} cap2={:#x} sdma={} adma2={} hs={} base_clk_mhz={} \
             max_blk_len={} sdr50={} sdr104={} ddr50={}",
            self.regs.capabilities1.get(),
            self.regs.capabilities2.get(),
            cap1.is_set(CAPABILITIES1::SDMA_SUPPORT),
            cap1.is_set(CAPABILITIES1::ADMA2_SUPPORT),
            cap1.is_set(CAPABILITIES1::HS_SUPPORT),
            cap1.read(CAPABILITIES1::BASE_CLK_FREQ),
            cap1.read(CAPABILITIES1::MAX_BLK_LEN),
            cap2.is_set(CAPABILITIES2::SDR50_SUPPORT),
            cap2.is_set(CAPABILITIES2::SDR104_SUPPORT),
            cap2.is_set(CAPABILITIES2::DDR50_SUPPORT),
        );
        log::warn!(
            "sdmmc host: host={:#x} clk={:#x} dma_sel={} hs_en={} freq_sel={} up_freq_sel={} \
             sd_clk_en={}",
            self.regs.host_ctl1_pwr_bg_wup.get(),
            self.regs.clk_ctl.get(),
            host.read(HOST_CTL1_PWR_BG_WUP::DMA_SEL),
            host.read(HOST_CTL1_PWR_BG_WUP::HS_EN),
            clk.read(CLK_CTL::FREQ_SEL),
            clk.read(CLK_CTL::UP_FREQ_SEL),
            clk.is_set(CLK_CTL::SD_CLK_EN),
        );
    }

    /// 打印 DMA 相关寄存器原始状态。
    ///
    /// 该函数使用 warn 级别，便于在 `LOG=warn` 的稳定内核中只保留探针输出，
    /// 不显示正常 PIO 读写路径的 debug 日志。
    pub fn dump_dma_state(&self, tag: &str) {
        log::warn!(
            "sdmmc dma state [{}]: present={:#x} int={:#x} int_en={:#x} sig_en={:#x} host={:#x} \
             clk={:#x} xfer={:#x} arg={:#x} blk={:#x} sdma_addr={:#x} auto_host2={:#x} \
             adma_err={:#x} adma_addr={:#x}_{:08x} caps={:#x}/{:#x}",
            tag,
            self.regs.present_state.get(),
            self.regs.norm_and_err_int_sts.get(),
            self.regs.norm_and_err_int_sts_en.get(),
            self.regs.norm_and_err_int_sig_en.get(),
            self.regs.host_ctl1_pwr_bg_wup.get(),
            self.regs.clk_ctl.get(),
            self.regs.xfer_mode_and_cmd.get(),
            self.regs.argument1.get(),
            self.regs.blk_size_and_cnt.get(),
            self.regs.sdma_sys_addr.get(),
            self.regs.auto_cmd_err_and_host_ctl2.get(),
            self.regs.adma_err_status.get(),
            self.regs.adma_sys_addr_high.get(),
            self.regs.adma_sys_addr_low.get(),
            self.regs.capabilities1.get(),
            self.regs.capabilities2.get(),
        );
    }

    /// 执行一次受控 SDMA 读探针。
    ///
    /// 只用于定位 DMA 状态：临时打开状态位使能、打印前后寄存器，然后恢复
    /// 原状态。无论成功失败，调用者都应继续使用稳定的 PIO 路径。
    pub fn probe_sdma_read_once(
        &self,
        block_id: u32,
        data: &mut [u8],
        dma_addr: u32,
    ) -> Result<(), CmdError> {
        const DMA_PROBE_INT_MASK: u32 = (1 << 25)  // ADMA_ERR
            | (1 << 24)  // AUTO_CMD_ERR
            | (1 << 22)  // DAT_ENDBIT_ERR
            | (1 << 21)  // DAT_CRC_ERR
            | (1 << 20)  // DAT_TOUT_ERR
            | (1 << 16)  // CMD_TOUT_ERR
            | (1 << 15)  // ERR_INT
            | (1 << 5)   // BUF_RRDY
            | (1 << 3)   // DMA_INT
            | (1 << 1)   // XFER_CMPL
            | (1 << 0); // CMD_CMPL

        log::warn!(
            "sdmmc dma probe: sdma read test block_id={} blocks={} dma_addr={:#x}",
            block_id,
            data.len() / BLOCK_SIZE,
            dma_addr
        );

        let old_sts_en = self.regs.norm_and_err_int_sts_en.get();
        let old_sig_en = self.regs.norm_and_err_int_sig_en.get();
        self.regs
            .norm_and_err_int_sts_en
            .set(old_sts_en | DMA_PROBE_INT_MASK);
        self.regs.norm_and_err_int_sig_en.set(old_sig_en);

        self.dump_dma_state("probe-before");
        let res = self.read_block_sdma(block_id, data, dma_addr);
        self.dump_dma_state("probe-after");

        self.regs.norm_and_err_int_sts_en.set(old_sts_en);
        self.regs.norm_and_err_int_sig_en.set(old_sig_en);
        log::warn!("sdmmc dma probe: result={:?}", res);

        res
    }

    /// 执行一次受控 ADMA2 读探针。
    ///
    /// 这是和 Linux 原版更接近的探针：构造 ADMA2 描述符、写 ADMA 地址、
    /// 选择 ADMA2，然后发 CMD18。失败时会打印完整 DMA 状态和描述符内容。
    pub fn probe_adma2_read_once(
        &self,
        block_id: u32,
        data: &mut [u8],
        dma_addr: u32,
        adma_table: &mut [Adma2Desc],
        adma_dma_addr: u32,
    ) -> Result<(), CmdError> {
        log::warn!(
            "sdmmc dma probe: adma2 read test block_id={} blocks={} dma_addr={:#x} adma_addr={:#x}",
            block_id,
            data.len() / BLOCK_SIZE,
            dma_addr,
            adma_dma_addr
        );

        self.dump_dma_state("adma2-probe-before");
        let res = self.read_block_adma2(block_id, data, dma_addr, adma_table, adma_dma_addr);
        self.dump_dma_state("adma2-probe-after");
        log::warn!("sdmmc dma probe: adma2 result={:?}", res);

        res
    }

    pub fn read_block_single(&self, block_id: u32, buffer: &mut [u8]) -> Result<(), CmdError> {
        assert_eq!(buffer.len(), 512);
        // 发送 CMD17 读取单块命令
        self.cmd_transfer(CommandType::CMD(17), block_id, 1, false)?;

        // 从数据缓冲区读取数据
        self.read_buff(buffer)?;

        // 等待数据传输完成
        let res = self.wait_for_xfer_done();
        // 清除中断状态寄存器
        self.regs
            .norm_and_err_int_sts
            .set(self.regs.norm_and_err_int_sts.get());
        res
    }

    /// 从 SD 卡读取一个数据块 (512 字节)
    ///
    /// # 参数
    /// - `block_id`: 要读取的块号 (逻辑块地址 LBA)
    /// - `data`: 用于存储读取数据的缓冲区，必须为 512 字节
    ///
    /// # 返回值
    /// - `Ok(())`: 读取成功
    /// - `Err(CmdError)`: 读取失败，返回错误类型
    pub fn read_block(&self, block_id: u32, data: &mut [u8]) -> Result<(), CmdError> {
        let blk_cnt = data.len() / BLOCK_SIZE;
        log::debug!("reading {} blocks", blk_cnt);
        // 发送 CMD17 读取单块命令
        self.cmd_transfer(CommandType::CMD(18), block_id, blk_cnt as _, false)?;
        log::debug!(
            "blk cnt: {}",
            self.regs.blk_size_and_cnt.read(BLK_SIZE_AND_CNT::BLK_CNT)
        );
        // 从数据缓冲区读取数据
        self.read_buff(data)?;
        // 等待数据传输完成
        let res = self.wait_for_xfer_done();
        // 清除中断状态寄存器
        self.regs
            .norm_and_err_int_sts
            .set(self.regs.norm_and_err_int_sts.get());
        res
    }

    /// 使用 SDHCI SDMA 读取连续块。
    ///
    /// `dma_addr` 必须是 `data` 对应的物理地址，调用者负责保证 DMA buffer
    /// 在本次传输期间有效且物理连续。若能力位显示不支持 SDMA，则返回错误，
    /// 由上层决定是否回退到 PIO。
    pub fn read_block_sdma(
        &self,
        block_id: u32,
        data: &mut [u8],
        dma_addr: u32,
    ) -> Result<(), CmdError> {
        if data.is_empty() || data.len() % BLOCK_SIZE != 0 {
            return Err(CmdError::InvalidParam);
        }
        if !self.regs.capabilities1.is_set(CAPABILITIES1::SDMA_SUPPORT) {
            return Err(CmdError::Unsupported);
        }

        let blk_cnt = data.len() / BLOCK_SIZE;
        if blk_cnt > u16::MAX as usize {
            return Err(CmdError::InvalidParam);
        }

        log::debug!(
            "sdma read block_id={} blocks={} dma_addr={:#x}",
            block_id,
            blk_cnt,
            dma_addr
        );

        self.regs
            .host_ctl1_pwr_bg_wup
            .modify(HOST_CTL1_PWR_BG_WUP::DMA_SEL::SDMA);
        self.regs
            .sdma_sys_addr
            .write(SDMA_SYS_ADDR::ADDR.val(dma_addr));
        self.regs.blk_size_and_cnt.write(
            BLK_SIZE_AND_CNT::XFER_BLK_SIZE.val(BLOCK_SIZE as u32)
                + BLK_SIZE_AND_CNT::BLK_CNT.val(blk_cnt as u32)
                + BLK_SIZE_AND_CNT::SDMA_BUF_BDARY.val(0x7),
        );
        self.cmd_transfer(CommandType::CMD(18), block_id, blk_cnt as u32, true)?;
        // ~5s at typical poll rate; timeout lets upper layer fall back to PIO.
        const SDMA_XFER_TIMEOUT_POLLS: u32 = 5_000_000;
        let res = self.wait_for_xfer_done_timeout(SDMA_XFER_TIMEOUT_POLLS);
        self.regs
            .norm_and_err_int_sts
            .set(self.regs.norm_and_err_int_sts.get());
        if res.is_err() {
            self.reset_cmd_dat_lines("sdma read failed");
        }
        res
    }

    /// 使用 SDHCI ADMA2 读取连续块。
    ///
    /// 该路径对照 Linux `sdhci_prepare_data()`：
    /// 1. 调用者提供已映射的连续 DMA buffer，相当于 Linux `dma_map_sg()` 后的地址。
    /// 2. `build_adma2_table()` 构建 ADMA2 描述符，相当于 `sdhci_adma_table_pre()`。
    /// 3. 写入 `ADMA_ADDRESS` 并选择 ADMA2，相当于 `sdhci_set_adma_addr()` + `sdhci_config_dma()`。
    /// 4. 发送 CMD18 时置 `DMA_EN`，等待 `XFER_CMPL`。
    pub fn read_block_adma2(
        &self,
        block_id: u32,
        data: &mut [u8],
        dma_addr: u32,
        adma_table: &mut [Adma2Desc],
        adma_dma_addr: u32,
    ) -> Result<(), CmdError> {
        if data.is_empty() || data.len() % BLOCK_SIZE != 0 {
            return Err(CmdError::InvalidParam);
        }
        if !self.regs.capabilities1.is_set(CAPABILITIES1::ADMA2_SUPPORT) {
            return Err(CmdError::Unsupported);
        }
        if dma_addr % ADMA2_DATA_ALIGN != 0 || adma_dma_addr as usize % ADMA2_DESC_ALIGN != 0 {
            return Err(CmdError::InvalidParam);
        }

        let blk_cnt = data.len() / BLOCK_SIZE;
        if blk_cnt > u16::MAX as usize {
            return Err(CmdError::InvalidParam);
        }

        self.build_adma2_table(dma_addr, data.len(), adma_table)?;
        // Linux 的 dma_map_sg()/dma_alloc_coherent 会处理一致性；裸机需显式处理。
        dma_cache_invalidate(dma_addr, data.len());
        dma_cache_clean(adma_dma_addr, core::mem::size_of_val(adma_table));
        dma_fence_for_device();

        log::debug!(
            "adma2 read block_id={} blocks={} dma_addr={:#x} adma_addr={:#x} descs={}",
            block_id,
            blk_cnt,
            dma_addr,
            adma_dma_addr,
            adma_table.iter().take_while(|desc| desc.cmd != 0).count()
        );

        let old_sts_en = self.regs.norm_and_err_int_sts_en.get();
        self.regs
            .norm_and_err_int_sts_en
            .set(old_sts_en | DMA_XFER_INT_MASK);

        self.regs
            .host_ctl1_pwr_bg_wup
            .modify(HOST_CTL1_PWR_BG_WUP::DMA_SEL::ADMA64);
        self.regs.adma_sys_addr_low.set(adma_dma_addr);
        self.regs.adma_sys_addr_high.set(0);
        self.regs.blk_size_and_cnt.write(
            BLK_SIZE_AND_CNT::XFER_BLK_SIZE.val(BLOCK_SIZE as u32)
                + BLK_SIZE_AND_CNT::BLK_CNT.val(blk_cnt as u32)
                + BLK_SIZE_AND_CNT::SDMA_BUF_BDARY.val(0x7),
        );

        let cmd_res = self.cmd_transfer(CommandType::CMD(18), block_id, blk_cnt as u32, true);
        if let Err(err) = cmd_res {
            self.dump_adma2_failure("adma2-cmd-fail", block_id, blk_cnt, adma_table, err);
            self.dump_dma_state("adma2-cmd-fail");
            self.regs.norm_and_err_int_sts_en.set(old_sts_en);
            self.recover_after_multi_block_error("adma2 cmd failed");
            return Err(err);
        }

        // 与现有 SDMA 探针相同，先用轮询验证 ADMA2 数据路径；后续可接 PLIC IRQ 0x24。
        const ADMA2_XFER_TIMEOUT_POLLS: u32 = 5_000_000;
        let res = self.wait_for_xfer_done_timeout(ADMA2_XFER_TIMEOUT_POLLS);
        dma_fence_for_cpu();
        dma_cache_invalidate(dma_addr, data.len());

        self.regs
            .norm_and_err_int_sts
            .set(self.regs.norm_and_err_int_sts.get());
        self.regs.norm_and_err_int_sts_en.set(old_sts_en);

        if res.is_err() {
            self.dump_adma2_failure(
                "adma2-xfer-fail",
                block_id,
                blk_cnt,
                adma_table,
                res.err().unwrap_or(CmdError::IntError),
            );
            self.dump_dma_state("adma2-xfer-fail");
            self.recover_after_multi_block_error("adma2 read failed");
        }

        res
    }

    fn build_adma2_table(
        &self,
        dma_addr: u32,
        len: usize,
        table: &mut [Adma2Desc],
    ) -> Result<(), CmdError> {
        if table.is_empty() {
            return Err(CmdError::InvalidParam);
        }

        for desc in table.iter_mut() {
            *desc = Adma2Desc::new();
        }

        let mut addr = dma_addr;
        let mut remaining = len;
        let mut desc_idx = 0usize;

        while remaining > 0 {
            if desc_idx + 1 >= table.len() {
                return Err(CmdError::InvalidParam);
            }

            let boundary_left = CVI_ADMA2_BOUNDARY_SIZE - (addr & (CVI_ADMA2_BOUNDARY_SIZE - 1));
            let chunk = remaining
                .min(ADMA2_MAX_DESC_LEN)
                .min(boundary_left as usize);

            table[desc_idx].set(ADMA2_TRAN_VALID, addr, 0, chunk);
            desc_idx += 1;
            addr = addr.wrapping_add(chunk as u32);
            remaining -= chunk;
        }

        table[desc_idx].set(ADMA2_NOP_END_VALID, 0, 0, 0);
        Ok(())
    }

    fn dump_adma2_failure(
        &self,
        tag: &str,
        block_id: u32,
        blk_cnt: usize,
        table: &[Adma2Desc],
        err: CmdError,
    ) {
        log::warn!(
            "sdmmc {}: block_id={} blocks={} err={:?} adma_err={:#x} present={:#x} int={:#x} \
             adma_addr={:#x}_{:08x}",
            tag,
            block_id,
            blk_cnt,
            err,
            self.regs.adma_err_status.get(),
            self.regs.present_state.get(),
            self.regs.norm_and_err_int_sts.get(),
            self.regs.adma_sys_addr_high.get(),
            self.regs.adma_sys_addr_low.get()
        );

        for (idx, desc) in table.iter().enumerate().take(4) {
            log::warn!(
                "sdmmc {}: desc[{}] cmd={:#x} len={:#x} addr={:#x}_{:08x}",
                tag,
                idx,
                desc.cmd,
                desc.len,
                desc.addr_hi,
                desc.addr_lo
            );
            if desc.cmd == ADMA2_NOP_END_VALID {
                break;
            }
        }
    }

    fn recover_after_multi_block_error(&self, reason: &str) {
        self.reset_cmd_dat_lines(reason);
        self.regs
            .host_ctl1_pwr_bg_wup
            .modify(HOST_CTL1_PWR_BG_WUP::DMA_SEL::SDMA);
        self.regs.adma_sys_addr_low.set(0);
        self.regs.adma_sys_addr_high.set(0);
        match self.cmd_transfer(CommandType::CMD(12), 0, 0, false) {
            Ok(()) => log::warn!("sdmmc recovery CMD12 ok: {}", reason),
            Err(err) => log::warn!("sdmmc recovery CMD12 failed: {} err={:?}", reason, err),
        }
        self.regs
            .norm_and_err_int_sts
            .set(self.regs.norm_and_err_int_sts.get());
    }

    /// 向 SD 卡写入一个数据块 (512 字节)
    ///
    /// # 参数
    /// - `block_id`: 要写入的块号 (逻辑块地址 LBA)
    /// - `data`: 要写入的数据，必须为 512 字节
    ///
    /// # 返回值
    /// - `Ok(())`: 写入成功
    /// - `Err(CmdError)`: 写入失败，返回错误类型
    pub fn write_block(&self, block_id: u32, data: &[u8]) -> Result<(), CmdError> {
        // 发送 CMD24 写入单块命令
        self.cmd_transfer(CommandType::CMD(24), block_id, 1, false)?;
        // 将数据写入数据缓冲区
        self.write_buff(data)?;
        // 等待数据传输完成
        let res = self.wait_for_xfer_done();
        // 清除中断状态寄存器
        self.regs
            .norm_and_err_int_sts
            .set(self.regs.norm_and_err_int_sts.get());
        res
    }

    /// 重置 SD 卡控制器配置
    ///
    /// 执行以下操作：
    /// 1. 关闭总线电源
    /// 2. 软件复位控制器
    /// 3. 重新启用电源 (3.3V)
    /// 4. 配置数据传输宽度为 4 位
    pub fn reset_config(&self) {
        // 关闭总线电源
        self.power_config(PowerLevel::Close);

        // 软件复位: 清除 DAT 线、CMD 线和全部复位位
        self.regs.clk_ctl.modify(
            CLK_CTL::SW_RST_DAT::CLEAR + CLK_CTL::SW_RST_CMD::CLEAR + CLK_CTL::SW_RST_ALL::CLEAR,
        );

        // 等待复位完成
        delay(0x1000);

        // 重新启用电源，设置为 3.3V
        self.power_config(PowerLevel::V33);
        self.apply_cv181x_ds_hs_phy_timing("reset");

        // 配置 4 位数据宽度
        self.regs
            .host_ctl1_pwr_bg_wup
            .modify(HOST_CTL1_PWR_BG_WUP::DAT_XFER_WIDTH::Width4Bit);
    }

    fn apply_cv181x_ds_hs_phy_timing(&self, tag: &str) {
        let mshc = self.regs.emmc_ctl.get() | CV181X_MSHC_DS_HS_BITS;
        self.regs.emmc_ctl.set(mshc);
        self.regs.phy_tx_rx_dly.set(CV181X_PHY_TX_RX_DLY_DS_HS);
        self.regs.phy_config.set(CV181X_PHY_CONFIG_DS_HS);
        log::warn!(
            "sdmmc cv181x ds/hs phy [{}]: mshc={:#x} phy_tx_rx_dly={:#x} phy_config={:#x}",
            tag,
            self.regs.emmc_ctl.get(),
            self.regs.phy_tx_rx_dly.get(),
            self.regs.phy_config.get()
        );
    }

    fn set_cv181x_tuning_tap(&self, tap: u32) {
        self.regs.clk_ctl.modify(CLK_CTL::SD_CLK_EN::CLEAR);
        let mshc = self.regs.emmc_ctl.get() & !(1 << 1);
        self.regs.emmc_ctl.set(mshc);
        self.regs.phy_tx_rx_dly.set((1 << 8) | (tap << 16));
        self.regs.phy_config.set(0);
        self.regs.clk_ctl.modify(CLK_CTL::SD_CLK_EN::SET);
        delay(0x100_000);
    }

    fn reset_after_tuning_pass(&self) {
        let sts = self.regs.norm_and_err_int_sts.get();
        self.regs
            .norm_and_err_int_sts
            .set(sts & !(1 << 5));
        self.regs
            .clk_ctl
            .modify(CLK_CTL::SW_RST_DAT::SET + CLK_CTL::SW_RST_CMD::SET);
        for _ in 0..100_000 {
            let clk = self.regs.clk_ctl.extract();
            if !clk.is_set(CLK_CTL::SW_RST_DAT) && !clk.is_set(CLK_CTL::SW_RST_CMD) {
                break;
            }
            delay(1);
        }
    }

    fn prepare_host_for_tuning(&self) {
        self.regs.auto_cmd_err_and_host_ctl2.modify(
            AUTO_CMD_ERR_AND_HOST_CTL2::SAMPLE_CLK_SEL::CLEAR
                + AUTO_CMD_ERR_AND_HOST_CTL2::EXECUTE_TUNE::CLEAR,
        );
        let host2 = self.regs.auto_cmd_err_and_host_ctl2.get();
        self.regs
            .auto_cmd_err_and_host_ctl2
            .set(host2 & !(0x3 << 4));
    }

    fn set_uhs_sdr50_signaling(&self) {
        self.regs.auto_cmd_err_and_host_ctl2.modify(
            AUTO_CMD_ERR_AND_HOST_CTL2::EN_18_SIG::SET
                + AUTO_CMD_ERR_AND_HOST_CTL2::UHS_MODE_SEL::SDR50
                + AUTO_CMD_ERR_AND_HOST_CTL2::SAMPLE_CLK_SEL::CLEAR
                + AUTO_CMD_ERR_AND_HOST_CTL2::EXECUTE_TUNE::CLEAR,
        );
    }

    fn scr_raw_word0(scr: &[u8; SD_SCR_LEN]) -> u32 {
        // Match Linux: raw_scr[0] = be32_to_cpu(*(u32 *)&scr_bytes[0]).
        u32::from_be_bytes([scr[0], scr[1], scr[2], scr[3]])
    }

    fn scr_supports_uhs(scr: &[u8; SD_SCR_LEN]) -> bool {
        let raw_scr0 = Self::scr_raw_word0(scr);
        let sda_vsn = (raw_scr0 >> 24) & 0x0f;
        if sda_vsn >= 3 {
            return true;
        }
        if sda_vsn == 2 {
            return (raw_scr0 >> 15) & 1 != 0;
        }
        false
    }

    fn tuning_mask_set(mask: &mut [u8; 16], bit: usize) {
        mask[bit / 8] |= 1 << (bit % 8);
    }

    fn tuning_mask_get(mask: &[u8; 16], bit: usize) -> bool {
        (mask[bit / 8] & (1 << (bit % 8))) != 0
    }

    fn read_scr(&self, rca: u32, scr: &mut [u8; SD_SCR_LEN]) -> Result<(), CmdError> {
        let sdma_boundary = self
            .regs
            .blk_size_and_cnt
            .read(BLK_SIZE_AND_CNT::SDMA_BUF_BDARY);
        self.regs.blk_size_and_cnt.write(
            BLK_SIZE_AND_CNT::XFER_BLK_SIZE.val(SD_SCR_LEN as u32)
                + BLK_SIZE_AND_CNT::BLK_CNT.val(1)
                + BLK_SIZE_AND_CNT::SDMA_BUF_BDARY.val(sdma_boundary),
        );

        self.cmd_transfer(CommandType::CMD(55), rca, 0, false)?;
        let res = self
            .cmd_transfer(CommandType::ACMD(51), 0, 1, false)
            .and_then(|()| {
                self.read_buff(scr)?;
                self.wait_for_xfer_done()
            });
        self.regs
            .norm_and_err_int_sts
            .set(self.regs.norm_and_err_int_sts.get());
        self.restore_default_block_size();
        res
    }

    fn send_tuning_block(&self) -> Result<(), CmdError> {
        let sdma_boundary = self
            .regs
            .blk_size_and_cnt
            .read(BLK_SIZE_AND_CNT::SDMA_BUF_BDARY);
        self.regs.blk_size_and_cnt.write(
            BLK_SIZE_AND_CNT::XFER_BLK_SIZE.val(SD_TUNING_BLOCK_LEN as u32)
                + BLK_SIZE_AND_CNT::BLK_CNT.val(1)
                + BLK_SIZE_AND_CNT::SDMA_BUF_BDARY.val(sdma_boundary),
        );

        let mut buf = [0u8; SD_TUNING_BLOCK_LEN];
        let res = self
            .cmd_transfer(CommandType::CMD(19), 0, 1, false)
            .and_then(|()| {
                self.read_buff(&mut buf)?;
                self.wait_for_xfer_done()
            });
        self.regs
            .norm_and_err_int_sts
            .set(self.regs.norm_and_err_int_sts.get());
        self.restore_default_block_size();

        res.and_then(|()| {
            if buf == TUNING_BLK_PATTERN_4BIT {
                Ok(())
            } else {
                Err(CmdError::IntError)
            }
        })
    }

    fn execute_cv181x_tuning(&self) -> Result<u32, CmdError> {
        let mut tuning_result = [0u8; 16];
        let mut rx_lead_lag_result = [0u8; 16];

        self.prepare_host_for_tuning();

        for tap in 0..TUNE_MAX_PHCODE {
            let mut retry_cnt = 0;
            self.set_cv181x_tuning_tap(tap as u32);
            let reg_rx_lead_lag = self.regs.phy_dly_sts.get() & (1 << 1);

            loop {
                match self.send_tuning_block() {
                    Ok(()) => {
                        if retry_cnt < MAX_TUNING_CMD_RETRY_COUNT {
                            retry_cnt += 1;
                            continue;
                        }
                        break;
                    }
                    Err(_) => {
                        Self::tuning_mask_set(&mut tuning_result, tap);
                        break;
                    }
                }
            }

            if reg_rx_lead_lag != 0 {
                Self::tuning_mask_set(&mut rx_lead_lag_result, tap);
            }
        }

        self.reset_after_tuning_pass();

        let mut max_window_idx = -1i32;
        let mut max_window_size = 0u16;
        let mut cur_window_idx = -1i32;
        let mut cur_window_size = 0u16;
        let mut final_tap = -1i32;

        for tap in 0..TUNE_MAX_PHCODE {
            if !Self::tuning_mask_get(&tuning_result, tap) {
                if cur_window_idx < 0 {
                    cur_window_idx = tap as i32;
                }
                cur_window_size += 1;
                if cur_window_size > max_window_size {
                    max_window_size = cur_window_size;
                    max_window_idx = cur_window_idx;
                    if max_window_size >= TAP_WINDOW_THLD {
                        final_tap = cur_window_idx + (max_window_size as i32 / 2);
                    }
                }
            } else {
                cur_window_idx = -1;
                cur_window_size = 0;
            }
        }

        if final_tap < 0 {
            if max_window_idx >= 0 && max_window_size > 0 {
                final_tap = max_window_idx + (max_window_size as i32 / 2);
            } else {
                log::warn!(
                    "sdmmc tuning failed: max_window_idx={} max_window_size={}",
                    max_window_idx,
                    max_window_size
                );
                return Err(CmdError::Unsupported);
            }
        }

        log::warn!(
            "sdmmc tuning: max_window_idx={} max_window_size={} final_tap={}",
            max_window_idx,
            max_window_size,
            final_tap
        );

        self.set_cv181x_tuning_tap(final_tap as u32);
        self.send_tuning_block()?;
        Ok(final_tap as u32)
    }

    fn switch_to_sdr50(&self) -> Result<(), CmdError> {
        let mut status = [0u8; SD_CMD6_SWITCH_STATUS_LEN];
        self.read_switch_status(SD_CMD6_SWITCH_SDR50_ARG, &mut status)?;

        let selected_group1 = status[16] & 0x0f;
        if selected_group1 != UHS_SDR50_BUS_SPEED {
            log::warn!(
                "sdmmc sdr50 switch returned group1={} status16={:#x}",
                selected_group1,
                status[16]
            );
            return Err(CmdError::Unsupported);
        }

        self.regs
            .host_ctl1_pwr_bg_wup
            .modify(HOST_CTL1_PWR_BG_WUP::HS_EN::NormalSpeed);
        self.set_uhs_sdr50_signaling();
        self.set_clock(SD_HIGH_SPEED_DIVIDER);
        log::warn!(
            "sdmmc sdr50 switch ok: divider={} host={:#x} host2={:#x} clk={:#x}",
            SD_HIGH_SPEED_DIVIDER,
            self.regs.host_ctl1_pwr_bg_wup.get(),
            self.regs.auto_cmd_err_and_host_ctl2.get(),
            self.regs.clk_ctl.get()
        );
        Ok(())
    }

    fn revert_card_to_high_speed(&self) {
        let mut status = [0u8; SD_CMD6_SWITCH_STATUS_LEN];
        if self
            .read_switch_status(SD_CMD6_SWITCH_HIGH_SPEED_ARG, &mut status)
            .is_ok()
        {
            log::warn!(
                "sdmmc reverted card to high speed group1={}",
                status[16] & 0x0f
            );
        }
        self.regs.auto_cmd_err_and_host_ctl2.modify(
            AUTO_CMD_ERR_AND_HOST_CTL2::UHS_MODE_SEL::SDR12
                + AUTO_CMD_ERR_AND_HOST_CTL2::EN_18_SIG::SET,
        );
        self.apply_cv181x_ds_hs_phy_timing("sdr50-revert");
    }

    fn try_enable_sdr50(&self, rca: u32) -> Result<(), CmdError> {
        if !self.regs.capabilities1.is_set(CAPABILITIES1::V18_SUPPORT)
            || !self.regs.capabilities2.is_set(CAPABILITIES2::SDR50_SUPPORT)
        {
            return Err(CmdError::Unsupported);
        }

        let mut scr = [0u8; SD_SCR_LEN];
        self.read_scr(rca, &mut scr)?;
        let raw_scr0 = Self::scr_raw_word0(&scr);
        let sda_vsn = (raw_scr0 >> 24) & 0x0f;
        let sda_spec3 = (raw_scr0 >> 15) & 1;
        if !Self::scr_supports_uhs(&scr) {
            log::warn!(
                "sdmmc sdr50: SCR lacks UHS (raw={:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x} \
                 raw0={:#x} sda_vsn={} spec3_bit={})",
                scr[0],
                scr[1],
                scr[2],
                scr[3],
                scr[4],
                scr[5],
                scr[6],
                scr[7],
                raw_scr0,
                sda_vsn,
                sda_spec3
            );
            return Err(CmdError::Unsupported);
        }

        let mut caps = [0u8; SD_CMD6_SWITCH_STATUS_LEN];
        self.read_switch_status(SD_CMD6_SWITCH_MODE0_ARG, &mut caps)?;
        if caps[13] & SD_MODE_UHS_SDR50 == 0 {
            log::warn!(
                "sdmmc sdr50: card lacks SDR50 support caps13={:#x} \
                 (sdr12={} sdr25={} sdr50={} sdr104={} ddr50={}); keep HS",
                caps[13],
                caps[13] & 0x01 != 0,
                caps[13] & 0x02 != 0,
                caps[13] & 0x04 != 0,
                caps[13] & 0x08 != 0,
                caps[13] & 0x10 != 0,
            );
            return Err(CmdError::Unsupported);
        }

        self.switch_to_sdr50()?;
        match self.execute_cv181x_tuning() {
            Ok(tap) => {
                log::warn!(
                    "sdmmc sdr50 enabled: divider={} tap={} phy_tx_rx_dly={:#x} host2={:#x}",
                    SD_HIGH_SPEED_DIVIDER,
                    tap,
                    self.regs.phy_tx_rx_dly.get(),
                    self.regs.auto_cmd_err_and_host_ctl2.get()
                );
                Ok(())
            }
            Err(err) => {
                log::warn!("sdmmc sdr50 tuning failed err={:?}", err);
                self.revert_card_to_high_speed();
                Err(err)
            }
        }
    }

    fn reset_cmd_dat_lines(&self, reason: &str) {
        log::warn!(
            "sdmmc reset cmd/dat lines: {} present={:#x} int={:#x}",
            reason,
            self.regs.present_state.get(),
            self.regs.norm_and_err_int_sts.get()
        );

        self.regs
            .clk_ctl
            .modify(CLK_CTL::SW_RST_DAT::SET + CLK_CTL::SW_RST_CMD::SET);

        for _ in 0..100_000 {
            let clk = self.regs.clk_ctl.extract();
            if !clk.is_set(CLK_CTL::SW_RST_DAT) && !clk.is_set(CLK_CTL::SW_RST_CMD) {
                break;
            }
            delay(1);
        }

        self.regs
            .norm_and_err_int_sts
            .set(SDMMC_CLEAR_ALL_INTERRUPTS);
        log::warn!(
            "sdmmc reset cmd/dat done: present={:#x} int={:#x} clk={:#x}",
            self.regs.present_state.get(),
            self.regs.norm_and_err_int_sts.get(),
            self.regs.clk_ctl.get()
        );
    }

    /// 等待命令完成
    ///
    /// 轮询中断状态寄存器，等待命令完成或错误发生
    pub fn wait_for_cmd_done(&self) -> Result<(), CmdError> {
        loop {
            let sts = self.regs.norm_and_err_int_sts.extract();
            // 检查是否发生错误中断
            if sts.is_set(NORM_AND_ERR_INT_STS::ERR_INT) {
                // 清除错误中断标志
                self.regs
                    .norm_and_err_int_sts
                    .write(NORM_AND_ERR_INT_STS::ERR_INT::SET);
                return Err(CmdError::IntError);
            }
            // 检查命令是否完成
            if sts.is_set(NORM_AND_ERR_INT_STS::CMD_CMPL) {
                // 清除命令完成标志
                self.regs
                    .norm_and_err_int_sts
                    .write(NORM_AND_ERR_INT_STS::CMD_CMPL::SET);
                return Ok(());
            }
            // 短暂延时，避免过度占用 CPU
            delay(1);
        }
    }

    /// 等待数据传输完成
    ///
    /// 轮询中断状态寄存器，等待数据传输完成或错误发生
    pub fn wait_for_xfer_done(&self) -> Result<(), CmdError> {
        self.wait_for_xfer_done_timeout(u32::MAX)
    }

    fn wait_for_xfer_done_timeout(&self, max_polls: u32) -> Result<(), CmdError> {
        for _ in 0..max_polls {
            let sts = self.regs.norm_and_err_int_sts.extract();
            // 检查传输是否完成
            if sts.is_set(NORM_AND_ERR_INT_STS::XFER_CMPL) {
                // 清除传输完成标志
                self.regs
                    .norm_and_err_int_sts
                    .write(NORM_AND_ERR_INT_STS::XFER_CMPL::SET);
                return Ok(());
            }
            // 检查是否发生错误中断
            if sts.is_set(NORM_AND_ERR_INT_STS::ERR_INT) {
                // 清除错误中断标志
                self.regs
                    .norm_and_err_int_sts
                    .write(NORM_AND_ERR_INT_STS::ERR_INT::SET);
                return Err(CmdError::IntError);
            }
            // 短暂延时
            delay(1);
        }
        Err(CmdError::DataTimeout)
    }

    /// 发送 SD 命令并等待响应
    ///
    /// # 参数
    /// - `cmd`: 命令类型 (CMD 或 ACMD)
    /// - `arg`: 命令参数 (32位)
    /// - `blk_cnt`: 数据块数量 (0 表示无数据传输)
    ///
    /// # 返回值
    /// - `Ok(())`: 命令执行成功
    /// - `Err(CmdError)`: 命令执行失败
    pub fn cmd_transfer(
        &self,
        cmd: CommandType,
        arg: u32,
        blk_cnt: u32,
        dma: bool,
    ) -> Result<(), CmdError> {
        log::debug!(
            "sdmmc cmd start: cmd={} arg={:#x} blk_cnt={} dma={}",
            cmd.num(),
            arg,
            blk_cnt,
            dma
        );
        // 等待命令线和数据线空闲
        const CMD_IDLE_TIMEOUT_POLLS: u32 = 1_000_000;
        let mut idle_polls = 0;
        while self.regs.present_state.any_matching_bits_set(
            PRESENT_STATE::CMD_INHIBIT::SET + PRESENT_STATE::CMD_INHIBIT_DAT::SET,
        ) {
            if idle_polls >= CMD_IDLE_TIMEOUT_POLLS {
                log::warn!(
                    "sdmmc cmd wait idle timeout: cmd={} present={:#x} int={:#x} clk={:#x}",
                    cmd.num(),
                    self.regs.present_state.get(),
                    self.regs.norm_and_err_int_sts.get(),
                    self.regs.clk_ctl.get()
                );
                self.reset_cmd_dat_lines("cmd wait idle timeout");
                return Err(CmdError::DataTimeout);
            }
            idle_polls += 1;
            delay(1);
        }

        // 构建命令寄存器值
        let mut xfer_mode = XFER_MODE_AND_CMD::CMD_IDX.val(cmd.num() as u32);

        // 根据命令类型设置数据传输标志
        match cmd {
            CommandType::CMD(6) | CommandType::CMD(17) | CommandType::CMD(19) | CommandType::ACMD(51)
            => {
                // 读取命令: 有数据，读方向
                xfer_mode +=
                    XFER_MODE_AND_CMD::DATA_PRESENT::SET + XFER_MODE_AND_CMD::DAT_XFER_DIR::Read;
            }
            CommandType::CMD(18) => {
                let sdma_boundary = self
                    .regs
                    .blk_size_and_cnt
                    .read(BLK_SIZE_AND_CNT::SDMA_BUF_BDARY);
                // 块大小 0x200 = 512 字节
                self.regs.blk_size_and_cnt.write(
                    BLK_SIZE_AND_CNT::XFER_BLK_SIZE.val(BLOCK_SIZE as u32)
                        + BLK_SIZE_AND_CNT::BLK_CNT.val(blk_cnt)
                        + BLK_SIZE_AND_CNT::SDMA_BUF_BDARY.val(sdma_boundary),
                );
                // 读取命令: 有数据，读方向
                xfer_mode += XFER_MODE_AND_CMD::DATA_PRESENT::SET
                    + XFER_MODE_AND_CMD::DAT_XFER_DIR::Read
                    + XFER_MODE_AND_CMD::BLK_CNT_EN::SET
                    + XFER_MODE_AND_CMD::AUTO_CMD_EN::AutoCmd12
                    + XFER_MODE_AND_CMD::MULTI_BLK_SEL::SET;
            }
            CommandType::CMD(24) => {
                // 写入命令: 有数据，写方向
                xfer_mode +=
                    XFER_MODE_AND_CMD::DATA_PRESENT::SET + XFER_MODE_AND_CMD::DAT_XFER_DIR::Write;
            }
            _ => {}
        }

        log::debug!(
            "blk cnt: {}",
            self.regs.blk_size_and_cnt.read(BLK_SIZE_AND_CNT::BLK_CNT)
        );

        if dma {
            xfer_mode += XFER_MODE_AND_CMD::DMA_EN::SET;
        }

        // 根据命令类型设置响应格式和校验标志
        match cmd {
            // R1 响应: 48 位，带 CRC 和索引校验
            CommandType::CMD(7)
            | CommandType::CMD(8)
            | CommandType::CMD(12)
            | CommandType::CMD(16)
            |             CommandType::CMD(6)
            | CommandType::CMD(17)
            | CommandType::CMD(18)
            | CommandType::CMD(19)
            | CommandType::CMD(24)
            | CommandType::ACMD(6)
            | CommandType::ACMD(42)
            | CommandType::ACMD(51) => {
                xfer_mode += XFER_MODE_AND_CMD::RESP_TYPE::Response48
                    + XFER_MODE_AND_CMD::CMD_CRC_CHK_EN::SET
                    + XFER_MODE_AND_CMD::CMD_IDX_CHK_EN::SET;
            }
            // R2 响应: 136 位，带 CRC 校验 (CID/CSD)
            CommandType::CMD(2) | CommandType::CMD(9) => {
                xfer_mode += XFER_MODE_AND_CMD::RESP_TYPE::Response136
                    + XFER_MODE_AND_CMD::CMD_CRC_CHK_EN::SET;
            }
            // R3 响应: 48 位，无校验 (OCR)
            CommandType::ACMD(41) | CommandType::CMD(58) => {
                xfer_mode += XFER_MODE_AND_CMD::RESP_TYPE::Response48;
            }
            // R6 响应: 48 位带忙，带 CRC 和索引校验 (RCA)
            CommandType::CMD(3) => {
                xfer_mode += XFER_MODE_AND_CMD::RESP_TYPE::Response48Busy
                    + XFER_MODE_AND_CMD::CMD_CRC_CHK_EN::SET
                    + XFER_MODE_AND_CMD::CMD_IDX_CHK_EN::SET;
            }
            _ => {}
        }

        // 设置超时时间 (0xe 表示最大超时)
        self.regs.clk_ctl.modify(CLK_CTL::TOUT_CNT::TMCLK2p27);

        // 清除所有中断状态
        self.regs
            .norm_and_err_int_sts
            .set(SDMMC_CLEAR_ALL_INTERRUPTS);
        log::debug!(
            "read cmd transfer: {:#x?}",
            self.regs.norm_and_err_int_sts_en.get()
        );

        // 写入命令参数
        self.regs.argument1.set(arg);

        // 写入命令和传输模式寄存器，触发命令发送
        self.regs.xfer_mode_and_cmd.write(xfer_mode);

        // 等待命令完成
        self.wait_for_cmd_done()?;

        // 读取响应寄存器 (必须读取，否则可能导致问题)
        let resp0 = self.regs.response0.get();
        let resp1 = self.regs.response1.get();
        let resp2 = self.regs.response2.get();
        let resp3 = self.regs.response3.get();

        log::trace!(
            "resp0: {:#x} resp1: {:#x} resp2: {:#x} resp3: {:#x}",
            resp0,
            resp1,
            resp2,
            resp3
        );
        log::debug!("sdmmc cmd done: cmd={} resp0={:#x}", cmd.num(), resp0);

        Ok(())
    }

    /// 获取响应寄存器 0 的值
    pub fn get_response0(&self) -> u32 {
        self.regs.response0.get()
    }

    /// 配置 SD 卡引脚 (PAD) 设置
    ///
    /// 初始化 SDIO0 接口的所有引脚配置
    pub fn pad_settings(&self) {
        // 配置 SD 电源开关控制寄存器
        self.top_regs
            .sd_pwrsw_ctrl
            .write(TOP_SD_PWRSW_CTRL::PWRSW_CTRL.val(0x9));

        if let Some(ref pinmux) = self.pinmux {
            // 配置引脚功能为 SDIO0
            pinmux.set_sd0_clk_func(FMUX_SD0_CLK::FSEL::Value::SDIO0_CLK);
            pinmux.set_sd0_cmd_func(FMUX_SD0_CMD::FSEL::Value::SDIO0_CMD);
            pinmux.set_sd0_d0_func(FMUX_SD0_D0::FSEL::Value::SDIO0_D0);
            pinmux.set_sd0_d1_func(FMUX_SD0_D1::FSEL::Value::SDIO0_D1);
            pinmux.set_sd0_d2_func(FMUX_SD0_D2::FSEL::Value::SDIO0_D2);
            pinmux.set_sd0_d3_func(FMUX_SD0_D3::FSEL::Value::SDIO0_D3);

            // 配置 IO 电气特性
            let ioblk_g10 = pinmux.ioblk_g10();

            // 配置驱动强度
            ioblk_g10
                .sd0_clk
                .set_drive_strength(DriveStrength::Level2 as u8);
            ioblk_g10
                .sd0_cmd
                .set_drive_strength(DriveStrength::Level2 as u8);
            ioblk_g10
                .sd0_d0
                .set_drive_strength(DriveStrength::Level2 as u8);
            ioblk_g10
                .sd0_d1
                .set_drive_strength(DriveStrength::Level2 as u8);
            ioblk_g10
                .sd0_d2
                .set_drive_strength(DriveStrength::Level2 as u8);
            ioblk_g10
                .sd0_d3
                .set_drive_strength(DriveStrength::Level2 as u8);

            // 配置上拉
            ioblk_g10.sd0_cmd.set_pull_up(true);
            ioblk_g10.sd0_d0.set_pull_up(true);
            ioblk_g10.sd0_d1.set_pull_up(true);
            ioblk_g10.sd0_d2.set_pull_up(true);
            ioblk_g10.sd0_d3.set_pull_up(true);
        }
    }

    /// 配置 SD 卡总线电源
    ///
    /// # 参数
    /// - `level`: 目标电压等级
    pub fn power_config(&self, level: PowerLevel) {
        match level {
            PowerLevel::V33 => {
                self.regs.host_ctl1_pwr_bg_wup.modify(
                    HOST_CTL1_PWR_BG_WUP::SD_BUS_VOL_SEL::V33
                        + HOST_CTL1_PWR_BG_WUP::SD_BUS_PWR::SET,
                );
                self.top_regs
                    .sd_pwrsw_ctrl
                    .write(TOP_SD_PWRSW_CTRL::PWRSW_CTRL.val(0x9));
            }
            PowerLevel::V30 => {
                self.regs.host_ctl1_pwr_bg_wup.modify(
                    HOST_CTL1_PWR_BG_WUP::SD_BUS_VOL_SEL::V30
                        + HOST_CTL1_PWR_BG_WUP::SD_BUS_PWR::SET,
                );
                self.top_regs
                    .sd_pwrsw_ctrl
                    .write(TOP_SD_PWRSW_CTRL::PWRSW_CTRL.val(0x9));
            }
            PowerLevel::V18 => {
                self.regs.host_ctl1_pwr_bg_wup.modify(
                    HOST_CTL1_PWR_BG_WUP::SD_BUS_VOL_SEL::V18
                        + HOST_CTL1_PWR_BG_WUP::SD_BUS_PWR::SET,
                );
                // 1.8V 模式需要额外配置
                self.top_regs
                    .sd_pwrsw_ctrl
                    .write(TOP_SD_PWRSW_CTRL::PWRSW_CTRL.val(0xd));

                // 配置时钟引脚 PAD 的驱动能力
                if let Some(ref pinmux) = self.pinmux {
                    pinmux
                        .ioblk_g10()
                        .sd0_clk
                        .set_drive_strength(DriveStrength::Level7 as u8);
                }
            }
            PowerLevel::Close => {
                self.regs
                    .host_ctl1_pwr_bg_wup
                    .modify(HOST_CTL1_PWR_BG_WUP::SD_BUS_PWR::CLEAR);
            }
        }

        // 等待电源稳定
        delay_long();
    }

    /// 设置 SD 卡时钟频率
    ///
    /// # 参数
    /// - `divider`: 时钟分频系数
    ///
    /// # 说明
    /// 输出时钟频率 = 内部时钟频率 / (2 × divider)
    pub fn set_clock(&self, divider: u8) {
        // 先禁用 SD 时钟输出
        self.regs.clk_ctl.modify(CLK_CTL::SD_CLK_EN::CLEAR);

        // 设置时钟分频系数
        self.regs
            .clk_ctl
            .modify(CLK_CTL::FREQ_SEL.val(divider as u32));

        // 使能内部时钟
        self.regs.clk_ctl.modify(CLK_CTL::INT_CLK_EN::SET);

        // 等待内部时钟稳定
        loop {
            if self.regs.clk_ctl.is_set(CLK_CTL::INT_CLK_STABLE) {
                break;
            }
            delay_short();
        }

        // 使能 SD 时钟输出
        self.regs.clk_ctl.modify(CLK_CTL::SD_CLK_EN::SET);

        // 等待时钟稳定
        delay_long();
    }

    /// 关闭 SD 卡时钟
    ///
    /// 在命令线和数据线都空闲时关闭时钟以节省功耗
    pub fn close_clock(&self) {
        // 检查命令线和数据线是否空闲
        if !self.regs.present_state.is_set(PRESENT_STATE::CMD_INHIBIT)
            && !self
                .regs
                .present_state
                .is_set(PRESENT_STATE::DAT_LINE_ACTIVE)
        {
            // 禁用 SD 时钟输出
            self.regs.clk_ctl.modify(CLK_CTL::SD_CLK_EN::CLEAR);
        }

        // 等待时钟关闭完成
        delay(0x100_0000);
    }

    /// 控制 SD 时钟使能
    ///
    /// # 参数
    /// - `en`: true 表示使能时钟，false 表示禁用时钟
    pub fn clk_en(&self, en: bool) {
        if en {
            self.regs.clk_ctl.modify(CLK_CTL::SD_CLK_EN::SET);
        } else {
            self.regs.clk_ctl.modify(CLK_CTL::SD_CLK_EN::CLEAR);
        }
    }

    fn restore_default_block_size(&self) {
        let sdma_boundary = self
            .regs
            .blk_size_and_cnt
            .read(BLK_SIZE_AND_CNT::SDMA_BUF_BDARY);
        self.regs.blk_size_and_cnt.write(
            BLK_SIZE_AND_CNT::XFER_BLK_SIZE.val(BLOCK_SIZE as u32)
                + BLK_SIZE_AND_CNT::BLK_CNT.val(1)
                + BLK_SIZE_AND_CNT::SDMA_BUF_BDARY.val(sdma_boundary),
        );
    }

    fn read_switch_status(
        &self,
        arg: u32,
        status: &mut [u8; SD_CMD6_SWITCH_STATUS_LEN],
    ) -> Result<(), CmdError> {
        let sdma_boundary = self
            .regs
            .blk_size_and_cnt
            .read(BLK_SIZE_AND_CNT::SDMA_BUF_BDARY);
        self.regs.blk_size_and_cnt.write(
            BLK_SIZE_AND_CNT::XFER_BLK_SIZE.val(SD_CMD6_SWITCH_STATUS_LEN as u32)
                + BLK_SIZE_AND_CNT::BLK_CNT.val(1)
                + BLK_SIZE_AND_CNT::SDMA_BUF_BDARY.val(sdma_boundary),
        );

        let res = self
            .cmd_transfer(CommandType::CMD(6), arg, 1, false)
            .and_then(|()| {
                self.read_buff(status)?;
                self.wait_for_xfer_done()
            });
        self.regs
            .norm_and_err_int_sts
            .set(self.regs.norm_and_err_int_sts.get());
        self.restore_default_block_size();
        res
    }

    fn switch_to_high_speed(&self) -> Result<(), CmdError> {
        let mut status = [0u8; SD_CMD6_SWITCH_STATUS_LEN];
        self.read_switch_status(SD_CMD6_SWITCH_HIGH_SPEED_ARG, &mut status)?;

        let selected_group1 = status[16] & 0x0f;
        if selected_group1 != 1 {
            log::warn!(
                "sdmmc high speed switch returned group1={} status16={:#x}; keep default speed",
                selected_group1,
                status[16]
            );
            return Err(CmdError::Unsupported);
        }

        self.regs
            .host_ctl1_pwr_bg_wup
            .modify(HOST_CTL1_PWR_BG_WUP::HS_EN::HighSpeed);
        self.set_clock(SD_HIGH_SPEED_DIVIDER);
        log::warn!(
            "sdmmc high speed enabled: divider={} host={:#x} clk={:#x}",
            SD_HIGH_SPEED_DIVIDER,
            self.regs.host_ctl1_pwr_bg_wup.get(),
            self.regs.clk_ctl.get()
        );
        Ok(())
    }

    /// 从数据缓冲区读取数据
    ///
    /// # 参数
    /// - `data`: 用于存储读取数据的缓冲区，必须 4 字节对齐。
    fn read_buff(&self, data: &mut [u8]) -> Result<(), CmdError> {
        assert!(data.len() % 4 == 0);

        for block_buf in data.chunks_mut(BLOCK_SIZE) {
            // 等待缓冲区读就绪
            loop {
                let sts = self.regs.norm_and_err_int_sts.extract();
                if sts.is_set(NORM_AND_ERR_INT_STS::BUF_RRDY) {
                    // 清除缓冲区读就绪标志
                    self.regs
                        .norm_and_err_int_sts
                        .write(NORM_AND_ERR_INT_STS::BUF_RRDY::SET);
                    break;
                }
                if sts.is_set(NORM_AND_ERR_INT_STS::ERR_INT) {
                    // 清除错误中断标志
                    self.regs
                        .norm_and_err_int_sts
                        .write(NORM_AND_ERR_INT_STS::ERR_INT::SET);
                    return Err(CmdError::IntError);
                }
                delay(1);
            }

            // 从数据端口寄存器读取数据，每次读取 32 位 (4 字节)。
            for chunk in block_buf.chunks_exact_mut(4) {
                let value = self.regs.buf_data_port.get();
                chunk.copy_from_slice(&value.to_le_bytes());
                delay(1);
            }
        }

        Ok(())
    }

    /// 向数据缓冲区写入数据
    ///
    /// # 参数
    /// - `data`: 要写入的数据，必须为 512 字节
    fn write_buff(&self, data: &[u8]) -> Result<(), CmdError> {
        assert!(data.len() == BLOCK_SIZE);

        // 等待缓冲区写就绪
        loop {
            let sts = self.regs.norm_and_err_int_sts.extract();
            if sts.is_set(NORM_AND_ERR_INT_STS::BUF_WRDY) {
                // 清除缓冲区写就绪标志
                self.regs
                    .norm_and_err_int_sts
                    .write(NORM_AND_ERR_INT_STS::BUF_WRDY::SET);
                break;
            }
            if sts.is_set(NORM_AND_ERR_INT_STS::ERR_INT) {
                // 清除错误中断标志
                self.regs
                    .norm_and_err_int_sts
                    .write(NORM_AND_ERR_INT_STS::ERR_INT::SET);
                return Err(CmdError::IntError);
            }
            delay(1);
        }

        // 向数据端口寄存器写入数据
        // 每次写入 32 位 (4 字节)，共写入 128 次
        for chunk in data.chunks_exact(4) {
            let value = u32::from_le_bytes(chunk.try_into().unwrap());
            self.regs.buf_data_port.set(value);
            delay(1);
        }
        Ok(())
    }

    /// 初始化 SD 卡
    ///
    /// 执行完整的 SD 卡初始化流程：
    /// 1. 检测 SD 卡是否插入
    /// 2. 配置引脚和控制器
    /// 3. 设置电源和时钟
    /// 4. 执行 SD 卡初始化命令序列
    /// 5. 配置 4 位总线宽度
    ///
    /// # 返回值
    /// - `Ok(())`: 初始化成功
    /// - `Err(CmdError)`: 初始化失败
    pub fn init(&self) -> Result<(), CmdError> {
        log::debug!("sdmmc init: enter");
        // 检测 SD 卡是否插入
        if !self.is_card_inserted() {
            log::warn!("SD card not inserted");
            return Ok(());
        }
        log::debug!("sdmmc init: card inserted");

        // 重置控制器配置
        log::debug!("sdmmc init: reset config");
        self.reset_config();

        // 设置电源为 1.8V (UHS-I 模式)
        log::debug!("sdmmc init: set power 1.8v");
        self.power_config(PowerLevel::V18);
        self.apply_cv181x_ds_hs_phy_timing("v18");

        // 设置时钟分频为 4 (默认速度初始化)
        log::debug!("sdmmc init: set initial clock");
        self.set_clock(SD_DEFAULT_SPEED_DIVIDER);

        // SD 卡初始化命令序列
        // CMD0: GO_IDLE_STATE - 复位所有卡到空闲状态
        log::debug!("sdmmc init: CMD0");
        self.cmd_transfer(CommandType::CMD(0), 0, 0, false)?;

        // CMD8: SEND_IF_COND - 发送接口条件
        // 参数 0x1aa: VHS=0x1 (2.7-3.6V), check pattern=0xaa
        log::debug!("sdmmc init: CMD8");
        self.cmd_transfer(CommandType::CMD(8), 0x1aa, 0, false)?;
        // 循环发送 ACMD41，等待卡初始化完成
        let mut acmd41_attempts = 0u32;
        loop {
            acmd41_attempts = acmd41_attempts.wrapping_add(1);
            log::debug!("sdmmc init: ACMD41 attempt {}", acmd41_attempts);
            // CMD55: APP_CMD - 表示下一条命令是应用命令
            self.cmd_transfer(CommandType::CMD(55), 0, 0, false)?;

            // ACMD41: SD_SEND_OP_COND - 发送操作条件
            // 参数说明:
            // - 0x4000_0000: HCS (高容量支持) 位
            // - 0x0030_0000: 电压窗口 (3.2-3.4V)
            // - 0x1FF << 15: 电压窗口 (2.7-3.6V)
            self.cmd_transfer(
                CommandType::ACMD(41),
                0x4000_0000 | 0x0030_0000 | (0x1FF << 15),
                0,
                false,
            )?;

            // 检查响应的 bit31 (忙标志)
            // 当 bit31 = 1 时，卡初始化完成
            if self.get_response0() >> 31 == 1 {
                log::debug!(
                    "sdmmc init: ACMD41 ready after {} attempts resp0={:#x}",
                    acmd41_attempts,
                    self.get_response0()
                );
                break;
            }

            // 等待一段时间后重试
            delay(0x100_0000);
        }

        // CMD2: ALL_SEND_CID - 获取卡识别号
        log::debug!("sdmmc init: CMD2");
        self.cmd_transfer(CommandType::CMD(2), 0, 0, false)?;

        // CMD3: SEND_RELATIVE_ADDR - 获取相对地址 (RCA)
        log::debug!("sdmmc init: CMD3");
        self.cmd_transfer(CommandType::CMD(3), 0, 0, false)?;

        // 从响应中提取 RCA (高 16 位)
        let rca = self.get_response0() & 0xffff0000;
        log::debug!("sdmmc init: RCA={:#x}", rca);

        // CMD9: SEND_CSD - 获取卡特定数据
        log::debug!("sdmmc init: CMD9");
        self.cmd_transfer(CommandType::CMD(9), rca, 0, false)?;

        // CMD7: SELECT_CARD - 选择卡进入传输状态
        log::debug!("sdmmc init: CMD7");
        self.cmd_transfer(CommandType::CMD(7), rca, 0, false)?;

        // 切换到 4 位总线宽度
        // CMD55: 应用命令前缀
        log::debug!("sdmmc init: CMD55 before ACMD6");
        self.cmd_transfer(CommandType::CMD(55), rca, 0, false)?;
        // ACMD6: SET_BUS_WIDTH - 参数 2 表示 4 位宽度
        log::debug!("sdmmc init: ACMD6 set 4-bit bus");
        self.cmd_transfer(CommandType::ACMD(6), 2, 0, false)?;

        // 配置主机控制器为 4 位模式
        self.regs
            .host_ctl1_pwr_bg_wup
            .modify(HOST_CTL1_PWR_BG_WUP::DAT_XFER_WIDTH::Width4Bit);

        let mut sdr50_enabled = false;
        if self.regs.capabilities2.is_set(CAPABILITIES2::SDR50_SUPPORT) {
            log::debug!("sdmmc init: try SDR50 + tuning");
            if self.try_enable_sdr50(rca).is_ok() {
                sdr50_enabled = true;
            }
        }

        if !sdr50_enabled {
            if self.regs.capabilities1.is_set(CAPABILITIES1::HS_SUPPORT) {
                log::debug!("sdmmc init: switch to high speed");
                if let Err(err) = self.switch_to_high_speed() {
                    log::warn!(
                        "sdmmc high speed switch failed err={:?}; using default speed",
                        err
                    );
                    self.set_clock(SD_DEFAULT_SPEED_DIVIDER);
                }
            } else {
                log::warn!("sdmmc high speed not supported by host; using default speed");
            }
        }

        self.dump_capabilities();
        log::warn!("sdmmc initialize done");
        log::debug!("sdmmc initialize done!");

        // 关闭时钟 (节省功耗，需要时再开启)
        self.clk_en(false);

        Ok(())
    }
}

/// 初始化 SD 卡
pub fn init() -> Result<Sdmmc, CmdError> {
    let sdmmc = unsafe { Sdmmc::new() };
    sdmmc.init()?;
    Ok(sdmmc)
}

#[inline(always)]
fn dma_fence_for_device() {
    #[cfg(target_arch = "riscv64")]
    unsafe {
        core::arch::asm!("fence rw, w", options(nostack, preserves_flags));
    }

    #[cfg(not(target_arch = "riscv64"))]
    core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::Release);
}

#[inline(always)]
fn dma_fence_for_cpu() {
    #[cfg(target_arch = "riscv64")]
    unsafe {
        core::arch::asm!("fence r, rw", options(nostack, preserves_flags));
    }

    #[cfg(not(target_arch = "riscv64"))]
    core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::Acquire);
}

const THEAD_CMO_BLOCK_SIZE: usize = 64;

fn dma_cache_clean(paddr: u32, size: usize) {
    thead_cache_op(paddr as usize, size, TheadCacheOp::Clean);
}

fn dma_cache_invalidate(paddr: u32, size: usize) {
    thead_cache_op(paddr as usize, size, TheadCacheOp::Invalidate);
}

#[derive(Clone, Copy)]
enum TheadCacheOp {
    Clean,
    Invalidate,
}

fn thead_cache_op(paddr: usize, size: usize, op: TheadCacheOp) {
    if size == 0 {
        return;
    }

    let mut addr = paddr & !(THEAD_CMO_BLOCK_SIZE - 1);
    let end = paddr.saturating_add(size);

    while addr < end {
        unsafe {
            match op {
                // th.dcache.cpa a0: clean D-cache line by physical address.
                TheadCacheOp::Clean => core::arch::asm!(
                    ".long 0x0295000b",
                    in("a0") addr,
                    options(nostack, preserves_flags)
                ),
                // th.dcache.ipa a0: invalidate D-cache line by physical address.
                TheadCacheOp::Invalidate => core::arch::asm!(
                    ".long 0x02a5000b",
                    in("a0") addr,
                    options(nostack, preserves_flags)
                ),
            }
        }
        addr += THEAD_CMO_BLOCK_SIZE;
    }

    unsafe {
        // th.sync.s: wait for all T-Head cache maintenance operations to complete.
        core::arch::asm!(".long 0x0190000b", options(nostack, preserves_flags));
    }
}
