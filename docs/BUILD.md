# SG2002 StarryOS 构建环境

本仓库**不包含**完整 StarryOS 内核与交叉工具链，仅提供补丁与用户态推理代码。构建前请在 `OSproj57` 工作区或本机准备好外部依赖。

## 外部依赖

| 依赖 | 建议路径 | 用途 |
|------|---------|------|
| StarryOS SG2002 内核 | `kernel/starryos-sg2002-dev/`（克隆上游后应用 `patches/`） | 内核构建 |
| Milk-V 工具链 | `../toolchains/milkv-host-tools/gcc/riscv64-linux-musl-x86_64` | 用户态交叉编译 |
| CVITEK TPU SDK | `../toolchains/tpu-sdk-sg200x` | CVI Runtime 链接 |

应用补丁见 [`patches/README.md`](../patches/README.md)。

## 构建内核

```bash
# 克隆上游后应用 patches/，再执行：
export MILKV_TOOLCHAIN=/path/to/riscv64-linux-musl-x86_64
chmod +x scripts/build_kernel.sh
./scripts/build_kernel.sh
```

产物：`kernel/starryos-sg2002-dev/StarryOS_sg2002.bin`

## 构建 ACT 推理程序

```bash
export TPU_SDK_ROOT=/path/to/tpu-sdk-sg200x
export SG2002_TOOLCHAIN_PREFIX=/path/to/riscv64-unknown-linux-musl-

deploy/cpp_cvi_sg2002/build_sg2002.sh
deploy/cpp_cvi_sg2002/package_sg2002.sh   # 生成 dist/sg2002-act-min/
```

`package_sg2002.sh` 从 `artifacts/sg2002_cvimodel/` 复制唯一部署模型，从 `config/`、`data/` 复制配置与评测数据，**不会在仓库内重复存放多份副本**。
