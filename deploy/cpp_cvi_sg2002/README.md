# ACT SG2002 CVI TPU Inference

This directory contains the SG2002 endpoint program for ACT inference through
the CVITEK/Sophon TPU runtime. It expects a TPU-MLIR generated `.cvimodel`.

## Build

Set the SDK and toolchain paths, then build:

```bash
export TPU_SDK_ROOT=/path/to/tpu-sdk-sg200x
export SG2002_TOOLCHAIN_PREFIX=/path/to/toolchain/bin/riscv64-unknown-linux-musl-

deploy/cpp_cvi_sg2002/build_sg2002.sh
```

The script builds the object target first and then links `bin/sg2002/act_cvi_infer`.

The verified output should look like:

```text
bin/sg2002/act_cvi_infer: ELF 64-bit LSB executable, UCB RISC-V, RVC,
interpreter /lib/ld-musl-riscv64v0p7_xthead.so.1, stripped
```

Create a board-side bundle:

```bash
export TPU_SDK_ROOT=/path/to/tpu-sdk-sg200x
export SG2002_TOOLCHAIN_PREFIX=/path/to/toolchain/bin/riscv64-unknown-linux-musl-

deploy/cpp_cvi_sg2002/package_sg2002.sh
```

This writes `dist/sg2002-act/` with `bin/`, `lib/`, `config/`, and `data/`.
Copy your generated `.cvimodel` into `dist/sg2002-act/models/` before moving it
to the board.

## Export CVI Model

The recommended SG2002 memory-first model keeps only the final decoder FFN
`linear2`, the final decoder residual, decoder norm, and ActionHead in BF16.
The rest of the model uses INT8.

Run inside the TPU-MLIR Python environment:

```bash
export PATH=/home/sakura/OSproj57/.conda-tpu-mlir/bin:$PATH

OUT_DIR=$PWD/artifacts/sg2002_cvimodel \
ONNX_MODEL=/home/sakura/OSproj57/proj57/artifacts/onnx_quant/act_finetuned_fp32.onnx \
DATASET_ROOT=/home/sakura/OSproj57/proj57/output/dataset \
BUILD_MIXED=1 \
MIXED_STRATEGY=decoder_last_linear2_bf16 \
deploy/cpp_cvi_sg2002/export_cvimodel.sh
```

Expected outputs:

```text
artifacts/sg2002_cvimodel/act_sg2002_bf16.cvimodel
artifacts/sg2002_cvimodel/act_sg2002_decoder_last_linear2_bf16.cvimodel
artifacts/sg2002_cvimodel/act_sg2002_decoder_last_linear2_bf16.qtable
```

Current verified model:

```text
BF16 baseline:                    96 MB
Memory-first mixed model:         50 MB
TPU-MLIR top compare:             cosine 0.993252, euclidean 0.850610
CVIMODEL simulator compare:       cosine 0.999713, euclidean 0.976040
```

The packaged copy is:

```text
dist/sg2002-act/models/act_sg2002_decoder_last_linear2_bf16.cvimodel
```

For direct deployment to the 256MB SG2002 target, use the minimal package:

```text
dist/sg2002-act-min/
```

It contains the executable, runtime libraries, `act_params.json`, full eval
images referenced by `eval_manifest.csv`, and only the recommended 50MB mixed
model. Current package size is about 59MB.

Additional verified mixed strategies:

```text
decoder_last_ffn_bf16:             52 MB, top cosine 0.994231, euclidean 0.862128
decoder_last_bf16:                 54 MB, top cosine 0.998878, euclidean 0.947656
decoder_tail_bf16:                 59 MB, top cosine 0.999589, euclidean 0.968028
decoder_bf16:                      68 MB, top cosine 0.999909, euclidean 0.986076
transformer_bf16_vision_int8:      84 MB, top cosine 0.999912, euclidean 0.986446
```

## Run On Board

Bundle these files on SG2002:

```text
act_cvi_infer
act_sg2002.cvimodel
act_params.json
input image(s)
libcviruntime.so
libcvikernel.so
libcvimath.so
```

Single frame:

```sh
export LD_LIBRARY_PATH=/root/act/lib:$LD_LIBRARY_PATH

/root/act/bin/act_cvi_infer \
  --model /root/act/models/act_sg2002.cvimodel \
  --image /root/act/data/frame_000000.jpg \
  --params /root/act/config/act_params.json \
  --state 0 0 \
  --warmup 1 \
  --runs 5 \
  --deadband 0.01
```

Or use the packaged helper:

```sh
cd /root/act
chmod +x run_sg2002.sh

./run_sg2002.sh single /root/act/data/frame_000000.jpg 0 0
```

Dataset evaluation:

```sh
/root/act/bin/act_cvi_infer \
  --model /root/act/models/act_sg2002.cvimodel \
  --params /root/act/config/act_params.json \
  --eval-manifest /root/act/data/eval_manifest.csv \
  --dataset-root /root/act/data \
  --eval-turn-eps 0.005 \
  --eval-progress 50
```

Packaged helper:

```sh
cd /root/act
./run_sg2002.sh eval /root/act/data/eval_manifest.csv /root/act/data
```

By default evaluation is closed-loop: after the first frame of each episode, the
next `state` input uses the previous predicted wheel speeds.
