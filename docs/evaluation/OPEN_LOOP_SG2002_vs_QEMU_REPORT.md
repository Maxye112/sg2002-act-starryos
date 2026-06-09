# 开环推理对比报告：SG2002 真机 vs QEMU StarryOS

> 生成日期：2026-06-06
> 评测协议：**开环**——每帧均使用 manifest 真值 state，不使用上一帧预测作为输入

## 1. 报告目的

将 SG2002 真机开环评测（`SG2002_raw.runlog`）与 QEMU 上单帧开环推理结果进行同条件对比，
统一在 10 个转弯评测帧上比较精度、耗时与内存。

**共同评测帧：** 37, 59, 228, 229, 313, 331, 392, 463, 542, 586

**真值来源：** `deploy/cpp_onnxruntime/data/eval_manifest.csv`

## 2. 运行环境

| 项目 | SG2002 真机 | QEMU StarryOS |
|------|------------|---------------|
| 硬件 | SG2002 / CV181x NPU | RISC-V 64 virt（QEMU TCG 模拟） |
| OS | StarryOS on SG2002 | StarryOS on QEMU |
| 推理运行时 | CVI SDK 1.4.0 | ONNX Runtime 1.26.0 CPU EP |
| 部署模型 | `artifacts/sg2002_cvimodel/act_sg2002_decoder_last_linear2_bf16.cvimodel`（50 MB） | ONNX（见下表） |
| 内存 | 板载 | QEMU `-m 2G` |
| 状态输入 | manifest `state_left/state_right`（`--eval-open-loop-state`） | `--state` 传入 manifest 真值 |
| 日志来源 | `/home/sakura/OSproj57/SG2002_raw.runlog` | `qemu_model_runs/nc_raw/*.log` |

### 2.1 SG2002 CVI 部署模型说明

| 项目 | 说明 |
|------|------|
| 正式产物路径 | `artifacts/sg2002_cvimodel/act_sg2002_decoder_last_linear2_bf16.cvimodel` |
| 文件大小 | 50 MB |
| 量化策略 | TPU-MLIR 混合量化 `decoder_last_linear2_bf16`：主体 **INT8**，decoder 最后一层 `linear2`、残差、norm 及 ActionHead 等为 **bf16** |
| 命名注意 | 文件名中的 `_bf16` 是导出策略名，**不代表整网 BF16**；应称为「INT8 混合 CVI 模型」 |
| I/O 精度 | 日志显示输入/输出 tensor 均为 **FP32**（`fmt=FP32`） |

### 2.2 QEMU 模型清单

| 标签 | 文件 | 大小 |
|------|------|------|
| FP32 | `act_finetuned_fp32.onnx` | 194 MB |
| 全FP16 | `act_finetuned_full_fp16_keep_io_fp32.onnx` | 97 MB |
| INT8+FP16 | `balancedcalib_static_qdq_conv_matmul_keep_action_head_fp16.onnx` | 50 MB |

### 2.3 量化导出流程（两模型对比）

本报告精度对比涉及的两个 50 MB 级模型，量化路线完全不同：

| 步骤 | SG2002 CVI 混合模型 | QEMU ONNX INT8+FP16 |
|------|-------------------|---------------------|
| 源模型 | `act_finetuned_fp32.onnx` | 同左 |
| 工具链 | TPU-MLIR + `model_deploy.py` | ONNX Runtime `quantize_static` + 后处理 |
| 校准集 | `eval_manifest.csv` 取 **128** 帧（直行/左转/右转均衡） | **balancedcalib** 取 **160** 帧（全部转弯帧 + 均衡 stop/forward） |
| 默认计算精度 | **INT8 symmetric**（`cv181x_int8_sym`） | **Static QDQ INT8**（weight `QInt8` 对称，activation `QUInt8` 非对称） |
| 混合高精度策略 | `qtable` 指定 4 个算子为 **bf16** | 排除 `/action_head/MatMul` 量化后，手动转 **FP16** |
| I/O | FP32（NPU 内部量化，接口不量化） | FP32（action 输出经 Cast 回 FP32） |
| 导出脚本 | `deploy/cpp_cvi_sg2002/export_cvimodel.sh` | `proj57/tools/eval_representative_calibration.py` |

### 2.4 SG2002 CVI 模型逐层量化

#### 2.4.1 策略配置（qtable，人工指定）

`decoder_last_linear2_bf16` 策略在 `qtable` 中**仅显式保留 4 个算子为 bf16**：

| 算子 | 所属子模块 | 作用 |
|------|-----------|------|
| `/decoder/layers.3/linear2/Add_output_0_Add` | decoder L3 FFN | 最后一层 FFN 的 `linear2` 输出 |
| `/decoder/layers.3/Add_5_output_0_Add` | decoder L3 FFN | 最后一层 FFN 残差连接 |
| `/decoder/norm/LayerNormalization_output_0_LayerNormalization` | decoder tail | 最终 LayerNorm |
| `action_Add` | action_head | 动作头偏置加法 / 输出 |

其余所有算子在部署时默认走 **INT8**。文件名中的 `_bf16` 仅表示「尾部少量 bf16」，**不是整网 BF16**。

#### 2.4.2 部署后实际精度（tensor_info，NPU 逐 tensor 统计）

TPU-MLIR 编译器会对 qtable 标记的 bf16 节点做**精度传播与算子融合**，因此实际运行的 bf16 tensor 远多于 qtable 的 4 条。以下为 `act_sg2002_decoder_last_linear2_bf16_tensor_info.txt` 中 **335 个唯一计算 tensor** 的统计（去重后）：

| 模块 | INT8 | BF16 | FP32 | 说明 |
|------|-----:|-----:|-----:|------|
| vision_encoder | 32 | 2 | 0 | 12 路 backbone Conv 为 INT8；2 个 bf16 为特征桥接 |
| encoder（4 层合计） | 72 | 48 | 0 | 每层约 18 INT8 / 12 BF16 |
| decoder（4 层合计） | 103 | 75 | 0 | 每层约 26 INT8 / 19 BF16；L3 FFN `linear2` 为 bf16 |
| action_head | 0 | 1 | 1 | `action_Add` 为 bf16，最终输出 tensor 为 fp32 |
| 其他（state/latent 等） | 5 | 1 | 0 | 输入投影旁路 |
| **合计** | **212** | **122** | **1** | bf16 占 unique tensor 的 **36.4%** |

#### 2.4.3 Encoder 逐层明细

| 层 | INT8 | BF16 | BF16 主要分布 | INT8 主要分布 |
|----|-----:|-----:|-------------|-------------|
| L0 | 18 | 12 | LayerNorm×5、self-attn MatMul×5、Softmax×1、Add×1 | FFN linear1/2 权重 MatMul、Add 累加、GELU |
| L1 | 18 | 12 | 同 L0 模式 | 同 L0 模式 |
| L2 | 18 | 12 | 同 L0 模式 | 同 L0 模式 |
| L3 | 18 | 12 | 同 L0 模式 | 同 L0 模式 |
| tail norm | 1 | 1 | 最终 LayerNorm 为 bf16 | — |

Encoder 各层结构对称。BF16 集中在 **self-attention 的 QKᵀ/AV MatMul、Softmax、LayerNorm**（TPU-MLIR 对注意力敏感路径自动保持高精度）；**FFN 的 linear1/linear2 Gemm 权重计算为 INT8**。

#### 2.4.4 Decoder 逐层明细

| 层 | INT8 | BF16 | BF16 主要分布 | INT8 主要分布 |
|----|-----:|-----:|-------------|-------------|
| L0 | 15 | 10 | cross-attn MatMul×4、Softmax×1、LayerNorm×2、Add×2 | FFN、部分 Add/Layout |
| L1 | 30 | 21 | self-attn×6、cross-attn×6、LayerNorm×6、Softmax×2 | FFN linear1/2、GELU |
| L2 | 30 | 21 | 同 L1 模式 | 同 L1 模式 |
| L3 | 28 | 23 | 同 L1 + **FFN linear2×2、GELU×1、Add×2（含 qtable 指定的 linear2/残差）** | FFN linear1 |
| tail norm | 0 | 1 | 最终 LayerNorm（qtable 指定） | — |

Decoder 比 Encoder 多 **cross-attention**，bf16 更多。唯一**人工额外保护**的是 L3 的 `linear2` + 残差（qtable 第 1、2 条），其余 bf16 主要来自注意力/LN 链路的编译器传播。

#### 2.4.5 Vision / Action Head

| 子模块 | 算子类型 | 精度 | 备注 |
|--------|---------|------|------|
| ResNet backbone | Conv×12、ReLU、MaxPool | INT8 | 全部卷积 INT8 对称量化 |
| `encoder_img_feat_input_proj` | Conv | INT8 | 视觉特征投影 |
| `encoder_img_feat` 桥接 | Add | BF16 | 与 transformer 对接的高精度桥接 |
| action_head | `action_Add` | BF16 | qtable 指定 |
| 模型输出 | action tensor | FP32 | CVI 运行时 I/O 为 FP32 |

### 2.5 QEMU ONNX INT8+FP16 模型逐层量化

对比基准为 `balancedcalib_static_qdq_conv_matmul_keep_action_head_fp16.onnx`（50 MB），生成步骤：

1. 对 FP32 ONNX 做 **static QDQ**，量化算子类型：`Conv`、`MatMul`、`Gemm`
2. **排除** `/action_head/MatMul`（不插入 QDQ）
3. 调用 `make_action_head_fp16()`：action head 输入 Cast→FP16，权重/偏置转 FP16，MatMul+Add 在 FP16 执行，输出 Cast→FP32

#### 2.5.1 全模型算子级统计

| 类别 | 数量 | 精度 |
|------|-----:|------|
| Conv / MatMul / Gemm（可量化计算） | 112 | **INT8 QDQ**（权重+激活量化，计算前 Dequantize） |
| LayerNorm | 22 | **FP32**（不量化） |
| Softmax | 12 | **FP32**（不量化） |
| action_head MatMul + Add | 2 | **FP16**（手动后处理） |
| 其他（Add/Mul/Relu/Transpose 等） | ~700+ | **FP32**（激活算子，在 DQ→FP32 域执行） |
| QuantizeLinear / DequantizeLinear | 248 / 370 | QDQ 辅助节点 |

#### 2.5.2 Encoder 逐层明细

每层结构相同（4 层对称）：

| 子模块 | 算子 | 精度 |
|--------|------|------|
| self_attn | Q/K/V/out 投影 MatMul×4 + QKᵀ MatMul + AV MatMul = **6** | INT8 QDQ |
| norm1 / norm2 | LayerNorm×2 | FP32 |
| self_attn | Softmax×1 | FP32 |
| FFN | linear1 Gemm + linear2 Gemm = **2** | INT8 QDQ |
| 尾部 | encoder norm LayerNorm×1 | FP32 |

每层合计：**8 个 INT8 QDQ 计算核** + **3 个 FP32 归一化/注意力激活核**。

#### 2.5.3 Decoder 逐层明细

每层结构相同（4 层对称）：

| 子模块 | 算子 | 精度 |
|--------|------|------|
| self_attn | MatMul×6 | INT8 QDQ |
| cross_attn (multihead_attn) | MatMul×6 | INT8 QDQ |
| norm1 / norm2 / norm3 | LayerNorm×3 | FP32 |
| self_attn + cross_attn | Softmax×2 | FP32 |
| FFN | linear1 + linear2 Gemm = **2** | INT8 QDQ |
| 尾部 | decoder norm LayerNorm×1 | FP32 |

每层合计：**14 个 INT8 QDQ 计算核** + **5 个 FP32 归一化/Softmax 核**。

> **与 CVI 的关键差异**：ONNX 侧 decoder L3 的 `linear2` Gemm 仍为 **INT8 QDQ**；CVI 侧 L3 `linear2` 被 qtable 显式提升为 **bf16**。

#### 2.5.4 Vision / 输入投影 / Action Head

| 子模块 | 算子 | 精度 |
|--------|------|------|
| ResNet backbone | Conv×21 | INT8 QDQ |
| `encoder_img_feat_input_proj` | Conv×1 | INT8 QDQ |
| `state_encoder` | Gemm×1 | INT8 QDQ |
| `latent_proj` | Gemm×1 | INT8 QDQ |
| backbone 激活（ReLU 等） | — | FP32 |
| action_head | MatMul + Add | **FP16**（输入/输出 Cast 包 FP32 边界） |

### 2.6 两模型量化策略差异小结

| 对比维度 | SG2002 CVI 混合 | QEMU ONNX INT8+FP16 |
|---------|----------------|---------------------|
| 量化覆盖范围 | 整网默认 INT8，qtable 局部 bf16 | 仅 Conv/MatMul/Gemm 插 QDQ |
| 注意力 MatMul | 编译后多为 **bf16** | **INT8 QDQ**（含 QKᵀ、AV） |
| Softmax / LayerNorm | 编译后多为 **bf16** | **FP32** |
| Decoder L3 FFN linear2 | **bf16**（显式策略目标） | **INT8 QDQ** |
| Action Head | **bf16**（`action_Add`） | **FP16**（MatMul 权重 + Cast） |
| 校准数据 | 128 帧 manifest 均衡采样 | 160 帧 balancedcalib（全覆盖转弯） |
| 运行时 | CVI NPU 原生 INT8/bf16 混合 | ORT CPU：QDQ 反量化到 FP32 再算 LN/Softmax |

这些差异直接解释了开环十帧上 SG2002 `pred_diff` 幅度系统性偏大（0.24–0.27 vs 0.21–0.23）：两端虽然都压缩到 ~50 MB，但**高精度子网划分不同**——CVI 保护 attention/LN 链为 bf16 且 L3 linear2 不量化；ONNX 保护 LN/Softmax 为 FP32 但 attention MatMul 仍 INT8，仅 action head 为 FP16。

## 3. 汇总指标

### 3.1 十帧转弯场景（核心对比）

| 平台 / 模型 | 左轮 MAE | 右轮 MAE | 轮速差 MAE | 方向准确率 | 平均耗时 (ms) | 峰值内存 (KB) |
|------------|---------|---------|-----------|-----------|-------------|-------------|
| **SG2002 CVI 混合(INT8+bf16)** | **0.032666** | **0.023419** | **0.055364** | **100%** | **110.8** | **55212** |
| QEMU FP32 | 0.012249 | 0.010429 | 0.022678 | 100% | 17537.3 | 224732 |
| QEMU INT8+FP16 | 0.012625 | 0.010341 | 0.022966 | 100% | 6882.6 | 86948 |
| QEMU 全FP16 | 0.012256 | 0.010425 | 0.022681 | 100% | 20766.0 | 227944 |

> SG2002 MAE 由 666 帧开环评测逐帧 pred 对 manifest 真值计算。
> SG2002 耗时为 666 帧 wall-clock 均摊（`stage=eval avg_ms=110.837`）；pipeline 均摊 `avg_pipeline_ms=99.337`，NPU 均摊 `avg_inference_ms=51.495`。
> QEMU 耗时为单帧 `inference_avg_ms`。

### 3.2 SG2002 全量开环评测（666 帧，参考）

| 指标 | 数值 |
|------|------|
| 评测模式 | `open_loop_gt_state` |
| 样本数 | 666 |
| 左轮 MAE | 0.028071 |
| 右轮 MAE | 0.028082 |
| 轮速差 MAE | 0.013837 |
| 轮速差 RMSE | 0.027674 |
| diff≤0.005 命中率 | 27.63% |
| diff≤0.01 命中率 | 63.06% |
| diff≤0.02 命中率 | 86.49% |
| 转弯方向准确率（56 帧） | 94.64% |
| 总评测耗时 | **73.8 s**（73817.6 ms） |
| 均摊 wall-clock | **110.8 ms/帧** |
| 均摊 pipeline | **99.3 ms/帧** |
| 均摊 NPU 推理 | **51.5 ms/帧** |
| 峰值 VmHWM | 55212 KB |

### 3.3 速度 / 内存对比（以 INT8+FP16 为 QEMU 代表）

| 对比项 | SG2002 | QEMU INT8+FP16 | 比值 |
|--------|--------|---------------|------|
| 均摊 wall-clock | 111 ms | 6883 ms | QEMU 慢 **62×** |
| 均摊 pipeline | 99 ms | 6883 ms | QEMU 慢 **69×** |
| 均摊 NPU 推理 | 51 ms | 6883 ms | QEMU 慢 **134×** |
| 峰值内存 | 54 MB | 85 MB | QEMU 多 **1.57×** |

## 4. 真值数据

| 帧 | 输入 state (左, 右) | 真值 diff | 转向 |
|----|-------------------|----------|------|
| 37 | (-0.100000, 0.100000) | -0.200000 | left |
| 59 | (-0.100000, 0.100000) | -0.200000 | left |
| 228 | (0.100000, -0.100000) | 0.200000 | right |
| 229 | (0.100000, -0.100000) | 0.200000 | right |
| 313 | (0.100000, -0.100000) | 0.200000 | right |
| 331 | (0.100000, -0.100000) | 0.200000 | right |
| 392 | (0.100000, -0.100000) | 0.200000 | right |
| 463 | (-0.100000, 0.100000) | -0.200000 | left |
| 542 | (-0.100000, 0.100000) | -0.200000 | left |
| 586 | (-0.100000, 0.100000) | -0.200000 | left |

## 5. 十帧逐帧对比

### 5.1 轮速差预测（SG2002 vs QEMU INT8+FP16）

| 帧 | SG2002 pred_diff | QEMU INT8 pred_diff | GT diff | SG2002 误差 | QEMU 误差 | SG2002 方向 | QEMU 方向 |
|----|-----------------|--------------------|---------|-----------|---------|-----------|---------|
| 37 | -0.243463 | -0.224817 | -0.200000 | 0.043463 | 0.024817 | left | left |
| 59 | -0.252881 | -0.215351 | -0.200000 | 0.052881 | 0.015351 | left | left |
| 228 | 0.271191 | 0.234948 | 0.200000 | 0.071191 | 0.034948 | right | right |
| 229 | 0.224024 | 0.219499 | 0.200000 | 0.024024 | 0.019499 | right | right |
| 313 | 0.249902 | 0.228740 | 0.200000 | 0.049902 | 0.028740 | right | right |
| 331 | 0.274610 | 0.232616 | 0.200000 | 0.074610 | 0.032616 | right | right |
| 392 | 0.270996 | 0.232867 | 0.200000 | 0.070996 | 0.032867 | right | right |
| 463 | -0.260791 | -0.212376 | -0.200000 | 0.060791 | 0.012376 | left | left |
| 542 | -0.244989 | -0.216069 | -0.200000 | 0.044989 | 0.016069 | left | left |
| 586 | -0.260791 | -0.212376 | -0.200000 | 0.060791 | 0.012376 | left | left |

### 5.2 QEMU 全精度路线（十帧 pred_diff）

| 帧 | SG2002 | INT8+FP16 | FP32 | 全FP16 | GT diff |
|----|--------|-----------|------|--------|---------|
| 37 | -0.243463 | -0.224817 | -0.224249 | -0.224240 | -0.200000 |
| 59 | -0.252881 | -0.215351 | -0.214072 | -0.214064 | -0.200000 |
| 228 | 0.271191 | 0.234948 | 0.233901 | 0.233920 | 0.200000 |
| 229 | 0.224024 | 0.219499 | 0.211934 | 0.211942 | 0.200000 |
| 313 | 0.249902 | 0.228740 | 0.226356 | 0.226357 | 0.200000 |
| 331 | 0.274610 | 0.232616 | 0.233039 | 0.233045 | 0.200000 |
| 392 | 0.270996 | 0.232867 | 0.232067 | 0.232087 | 0.200000 |
| 463 | -0.260791 | -0.212376 | -0.216768 | -0.216765 | -0.200000 |
| 542 | -0.244989 | -0.216069 | -0.217629 | -0.217625 | -0.200000 |
| 586 | -0.260791 | -0.212376 | -0.216768 | -0.216765 | -0.200000 |

### 5.3 QEMU INT8+FP16 逐帧明细

| 帧 | 预测左轮 | 预测右轮 | pred_diff | 决策 | 耗时 (ms) | VmHWM (KB) |
|----|---------|---------|-----------|------|----------|-----------|
| 37 | -0.115220 | 0.109597 | -0.224817 | left | 6995.2 | 86948 |
| 59 | -0.109223 | 0.106129 | -0.215351 | left | 6967.2 | 86948 |
| 228 | 0.119421 | -0.115526 | 0.234948 | right | 6907.7 | 86948 |
| 229 | 0.108897 | -0.110603 | 0.219499 | right | 6951.3 | 86948 |
| 313 | 0.115606 | -0.113134 | 0.228740 | right | 6904.4 | 86948 |
| 331 | 0.116630 | -0.115986 | 0.232616 | right | 6896.6 | 86948 |
| 392 | 0.117613 | -0.115253 | 0.232867 | right | 6819.3 | 86948 |
| 463 | -0.106989 | 0.105387 | -0.212376 | left | 6836.8 | 86948 |
| 542 | -0.109660 | 0.106409 | -0.216069 | left | 6856.5 | 86948 |
| 586 | -0.106989 | 0.105387 | -0.212376 | left | 6690.7 | 86948 |

### 5.4 SG2002 CVI 十帧逐帧明细（`SG2002_raw.runlog`）

| 帧 | 预测左轮 | 预测右轮 | pred_diff | GT 左/右 | 左轮误差 | 右轮误差 | 方向 |
|----|---------|---------|-----------|---------|---------|---------|------|
| 37 | -0.144531 | 0.098932 | -0.243463 | -0.100/0.100 | 0.044531 | 0.001068 | left |
| 59 | -0.148047 | 0.104834 | -0.252881 | -0.100/0.100 | 0.048047 | 0.004834 | left |
| 228 | 0.121191 | -0.150000 | 0.271191 | 0.100/-0.100 | 0.021191 | 0.050000 | right |
| 229 | 0.097461 | -0.126563 | 0.224024 | 0.100/-0.100 | 0.002539 | 0.026563 | right |
| 313 | 0.112402 | -0.137500 | 0.249902 | 0.100/-0.100 | 0.012402 | 0.037500 | right |
| 331 | 0.126172 | -0.148438 | 0.274610 | 0.100/-0.100 | 0.026172 | 0.048438 | right |
| 392 | 0.124121 | -0.146875 | 0.270996 | 0.100/-0.100 | 0.024121 | 0.046875 | right |
| 463 | -0.151562 | 0.109229 | -0.260791 | -0.100/0.100 | 0.051562 | 0.009229 | left |
| 542 | -0.144531 | 0.100458 | -0.244989 | -0.100/0.100 | 0.044531 | 0.000458 | left |
| 586 | -0.151562 | 0.109229 | -0.260791 | -0.100/0.100 | 0.051562 | 0.009229 | left |

## 6. 关键结论

### 6.1 精度（开环，同条件）

- **转向决策**：SG2002 与 QEMU 全部模型在 10 帧上方向准确率均为 **100%**。
- **十帧 MAE**：SG2002 左轮 **0.0327** / 右轮 **0.0234** / 轮速差 **0.0554**；QEMU INT8+FP16 左轮 **0.0126** / 右轮 **0.0103** / 轮速差 **0.0230**。
- SG2002 在转弯帧上**左轮误差显著大于右轮**（十帧左 0.033 vs 右 0.023），轮速差幅度系统性偏大（约 0.24–0.27 vs QEMU 0.21–0.23），但转向仍全部正确。
- **全量 666 帧**：SG2002 左/右 MAE 均约 **0.028**，轮速差 MAE **0.0138**（与 QEMU 十帧子集不可直接比，因含大量直行/前进帧）。
- 差异来自不同部署路线的**逐层量化划分**（见 §2.4–§2.6）：CVI 侧 attention/LN 多为 bf16 且 L3 `linear2` 不量化；ONNX 侧 attention MatMul 为 INT8、LN/Softmax 为 FP32。并非评测协议不同。
- SG2002 全量 666 帧开环 diff MAE 仅 **0.0138**，说明模型在开环条件下整体精度良好。

### 6.2 性能

- SG2002 666 帧均摊 wall-clock **~111 ms/帧**（pipeline **~99 ms**，NPU **~51 ms**），QEMU INT8 **~6883 ms/帧**，真机快约 **62 倍**（wall-clock）。
- SG2002 峰值内存 **~54 MB**（`VmHWM=55212`），QEMU INT8 **~84 MB**。
- QEMU 的价值在于验证 ONNX 推理链路与开环精度；**不能代表 SG2002 部署性能**。

### 6.3 与闭环评测的区别

此前 `SG2002.runlog`（闭环）在相同 10 帧上方向准确率仅 40%、diff MAE 0.223，
是因为 state 来自上一帧预测累积，而非 manifest 真值。
本报告采用开环协议，与 QEMU 单帧推理对齐，因此两者具有可比性。

### 6.4 部署建议

| 场景 | 建议 |
|------|------|
| 模型能力验证 / 与训练侧对齐 | 使用**开环** manifest 评测 |
| 真实小车部署评估 | 使用**闭环**评测，优化 state 反馈误差 |
| 无板卡时的功能验证 | QEMU + ONNX INT8+FP16 |
| 量产部署 | SG2002 + `decoder_last_linear2_bf16.cvimodel`（INT8 混合），闭环调优 |

## 7. 数据来源

| 文件 | 说明 |
|------|------|
| `docs/evaluation/SG2002_eval_666_timing.log` | 666 帧开环评测日志（精度 + 耗时 + 内存） |
| `docs/evaluation/SG2002_raw.runlog` | 历史同协议评测日志 |
| `qemu_model_runs/nc_raw/all_models.log` | QEMU FP32 / INT8+FP16 日志 |
| `qemu_model_runs/nc_raw/full_fp16.log` | QEMU 全 FP16 日志 |
| `qemu_model_runs/nc_raw/full_fp16_586.log` | QEMU 全 FP16 帧 586 补跑 |
| `qemu_model_runs/QEMU_INFERENCE_REPORT.md` | QEMU 完整推理报告 |
| `deploy/cpp_onnxruntime/data/eval_manifest.csv` | 评测清单与真值 |
| `artifacts/sg2002_cvimodel/act_sg2002_decoder_last_linear2_bf16_tensor_info.txt` | CVI 模型逐 tensor 精度 |
| `artifacts/sg2002_cvimodel/act_sg2002_decoder_last_linear2_bf16.qtable` | CVI 混合量化 qtable |
| `artifacts/onnx_quant/balancedcalib_static_qdq_conv_matmul_keep_action_head_fp16.onnx` | QEMU INT8+FP16 对比模型 |
| `proj57/tools/eval_representative_calibration.py` | ONNX balancedcalib 量化脚本 |
| `deploy/cpp_cvi_sg2002/export_cvimodel.sh` | CVI 模型导出脚本 |
