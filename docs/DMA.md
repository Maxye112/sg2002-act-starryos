# SG2002 / CV181x DMA Notes

This note summarizes the DMA-related Linux 5.10 dt-bindings from Sipeed's
LicheeRV-Nano tree and how they map to the current StarryOS SG2002 code.

References:

- CV181x DMA request map: <https://github.com/sipeed/LicheeRV-Nano-Build/blob/main/linux_5.10/include/dt-bindings/dma/cv181x-dmamap.h>
- CV180x DMA request map: <https://github.com/sipeed/LicheeRV-Nano-Build/blob/main/linux_5.10/include/dt-bindings/dma/cv180x-dmamap.h>
- Synopsys DesignWare DMAC binding bits: <https://github.com/sipeed/LicheeRV-Nano-Build/blob/main/linux_5.10/include/dt-bindings/dma/dw-dmac.h>
- AXI DMAC bus type binding: <https://github.com/sipeed/LicheeRV-Nano-Build/blob/main/linux_5.10/include/dt-bindings/dma/axi-dmac.h>

## Two DMA Engines

SG2002 exposes two different DMA concepts that should not be mixed:

1. SoC-level DesignWare DMA controller
   - Represented by `sg200x-bsp/src/dma`.
   - Uses request IDs such as `CVI_UART0_RX`, `CVI_I2C0_TX`, `CVI_SPI_NAND`.
   - Suitable for peripherals that expose external DMA handshakes.

2. SDHCI internal DMA engine
   - Represented by `sg200x-bsp/src/sdmmc`.
   - Uses SDHCI `DMA_SEL`, `SDMA_SYS_ADDR`, ADMA error/address registers.
   - SD/MMC is not listed in `cv181x-dmamap.h`, so SD card IO should use SDHCI
     SDMA/ADMA rather than the SoC-level DW DMA request map.

## CV181x DMA Request IDs

The Linux `cv181x-dmamap.h` request IDs are:

| ID | Request |
|----|---------|
| 0 | I2S0 RX |
| 1 | I2S0 TX |
| 2 | I2S1 RX |
| 3 | I2S1 TX |
| 4 | I2S2 RX |
| 5 | I2S2 TX |
| 6 | I2S3 RX |
| 7 | I2S3 TX |
| 8 | UART0 RX |
| 9 | UART0 TX |
| 10 | UART1 RX |
| 11 | UART1 TX |
| 12 | UART2 RX |
| 13 | UART2 TX |
| 14 | UART3 RX |
| 15 | UART3 TX |
| 16 | SPI0 RX |
| 17 | SPI0 TX |
| 18 | SPI1 RX |
| 19 | SPI1 TX |
| 20 | SPI2 RX |
| 21 | SPI2 TX |
| 22 | SPI3 RX |
| 23 | SPI3 TX |
| 24 | I2C0 RX |
| 25 | I2C0 TX |
| 26 | I2C1 RX |
| 27 | I2C1 TX |
| 28 | I2C2 RX |
| 29 | I2C2 TX |
| 30 | I2C3 RX |
| 31 | I2C3 TX |
| 32 | I2C4 RX |
| 33 | I2C4 TX |
| 34 | TDM0 RX |
| 35 | TDM0 TX |
| 36 | TDM1 RX |
| 37 | AUDSRC |
| 38 | SPI NAND |
| 39 | SPI NOR |
| 40 | UART4 RX |
| 41 | UART4 TX |
| 42 | SPI NOR1 |

The CV180x and CV181x request maps are identical in the Sipeed Linux tree.

## DesignWare DMAC Binding Bits

`dw-dmac.h` defines AHB protection bits:

| Bit | Name | Meaning |
|-----|------|---------|
| 0 | `DW_DMAC_HPROT1_PRIVILEGED_MODE` | Privileged transaction |
| 1 | `DW_DMAC_HPROT2_BUFFERABLE` | Bufferable transaction |
| 2 | `DW_DMAC_HPROT3_CACHEABLE` | Cacheable transaction |

These apply to the SoC-level DW DMA controller, not to SDHCI ADMA descriptors.

## AXI DMAC Bus Types

`axi-dmac.h` defines endpoint types:

| Value | Name |
|-------|------|
| 0 | `AXI_DMAC_BUS_TYPE_AXI_MM` |
| 1 | `AXI_DMAC_BUS_TYPE_AXI_STREAM` |
| 2 | `AXI_DMAC_BUS_TYPE_FIFO` |

## Current StarryOS Mapping

The following constants were added to `sg200x-bsp/src/dma/mod.rs`:

- `Cv181xDmaRequest`
- `DW_DMAC_HPROT1_PRIVILEGED_MODE`
- `DW_DMAC_HPROT2_BUFFERABLE`
- `DW_DMAC_HPROT3_CACHEABLE`
- `AXI_DMAC_BUS_TYPE_AXI_MM`
- `AXI_DMAC_BUS_TYPE_AXI_STREAM`
- `AXI_DMAC_BUS_TYPE_FIFO`

This is useful for UART/I2C/SPI/audio DMA later, but it does not accelerate SD
card IO directly.

## SD/MMC DMA Direction

The SD controller reports both SDMA and ADMA2 capabilities:

```text
sdma=true adma2=true hs=true base_clk_mhz=200
```

However, the SDMA probe shows:

```text
sdmmc dma state [probe-before]: ... int_en=0x37f003b ...
sdmmc reset cmd/dat lines: sdma read failed present=0x3f70202 int=0x0
sdmmc dma state [probe-after]: ... int=0x0 ...
sdmmc dma probe: result=Err(DataTimeout)
```

Interpretation:

- CMD18 is accepted by the card.
- Data transfer stays active (`RD_XFER_ACTIVE` / `CMD_INHIBIT_DAT`).
- No `XFER_CMPL`, `DMA_INT`, `ERR_INT`, or `ADMA_ERR` status appears even with
  status bits enabled.
- The SoC-level DMA request map does not contain SD/MMC, so trying to route SD
  card IO through `Cv181xDmaRequest` is probably the wrong model.

Recommended path:

1. Keep SDMA disabled by default.
2. Use PIO as the stable baseline.
3. Implement SDHCI ADMA2 descriptors inside `sdmmc`, not the SoC-level DW DMAC.
4. Add cache maintenance or use uncached DMA buffers before trusting DMA data.
5. Later connect PLIC IRQ 0x24 for completion/error wakeups.

## SDHCI ADMA Register Window

For ADMA2 experiments, the SDHCI register window now exposes:

| Offset | Field |
|--------|-------|
| 0x050 | Force Event raw window |
| 0x054 | ADMA Error Status raw window |
| 0x058 | ADMA System Address low |
| 0x05c | ADMA System Address high |

This matches the usual SDHCI layout more closely than treating 0x054 as the
ADMA address low word.

## Practical Next Step

For SD card IO acceleration, implement a separate `read_block_adma2()` path:

1. Allocate an aligned ADMA2 descriptor table.
2. Point ADMA system address registers at the descriptor table.
3. Set `HOST_CTL1.DMA_SEL = ADMA2`.
4. Issue `CMD18` with `DMA_EN` and `AUTO_CMD12`.
5. Poll `XFER_CMPL` / `ERR_INT` / `ADMA_ERR`.
6. Invalidate the CPU cache for the DMA buffer before copying data upward.
7. Keep PIO fallback.

