# StarryOS SG2002 内核补丁

本目录仅保留 **Proj57 任务一** 相关的有效修改，不含完整内核源码、WiFi 驱动或 VPSS 模块。

上游基线：[Starry-OS/StarryOS](https://github.com/Starry-OS/StarryOS)（SG2002 分支 / `starryos-sg2002-dev` 布局）。

## 补丁清单

| 模块 | 路径（相对 `starryos-sg2002-dev/`） | 说明 |
|------|-------------------------------------|------|
| ION carveout | `../axplat-riscv64-sg2002/axconfig.toml` | 256 MB 板预留 64 MB ION |
| SDMMC DMA | `sg200x-bsp/src/sdmmc/mod.rs`, `consts.rs` | SDHCI ADMA2/SDMA 多块读修复 |
| 块设备策略 | `arceos/modules/axdriver/src/drivers.rs` | ADMA2 探针与 PIO 回退 |
| 内存统计 | `core/src/task/memstat.rs`, `stat.rs` | VmHWM、resident、maps |
| procfs | `api/src/vfs/proc.rs` | `/proc/[pid]/statm`、`status` |
| TPU | `api/src/vfs/dev/tpu/` | `/dev/cvi-tpu0` 字符设备 |
| ION | `api/src/vfs/dev/ion/`, `api/src/file/ion.rs` | TPU DMA buffer 分配 |
| 设备注册 | `api/src/vfs/dev/mod.rs` | 注册 TPU/ION（**无 VPSS**） |

`starryos_memstat/` 为旧目录布局下的参考快照，便于对照审查；运行时代码以 `api/src/vfs/proc.rs` + `core/src/task/memstat.rs` 为准。

## 应用方式

```bash
# 1. 克隆上游 StarryOS SG2002 内核
git clone --depth 1 <your-starryos-sg2002-repo> kernel/starryos-sg2002-dev

# 2. 覆盖平台配置
cp -r patches/axplat-riscv64-sg2002 kernel/

# 3. 覆盖补丁文件（保持相对路径）
cp -r patches/starryos-sg2002-dev/* kernel/starryos-sg2002-dev/

# 4. 构建
export STARTRYOS_KERNEL=kernel/starryos-sg2002-dev
export MILKV_TOOLCHAIN=/path/to/milkv-host-tools/gcc/riscv64-linux-musl-x86_64
./scripts/build_kernel.sh
```

详细环境说明见 [`docs/BUILD.md`](../docs/BUILD.md)。
