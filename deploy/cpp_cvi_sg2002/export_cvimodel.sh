#!/usr/bin/env bash
set -euo pipefail

# Run this inside the TPU-MLIR environment after `source envsetup.sh`.
# The default paths assume this repository is mounted in the current workspace.

REPO_ROOT="${REPO_ROOT:-$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)}"
OUT_DIR="${OUT_DIR:-${REPO_ROOT}/artifacts/sg2002_cvimodel}"
ONNX_MODEL="${ONNX_MODEL:?Set ONNX_MODEL to act_finetuned_fp32.onnx}"
PARAMS="${PARAMS:-${REPO_ROOT}/config/act_params.json}"
MANIFEST="${MANIFEST:-${REPO_ROOT}/data/eval_manifest.csv}"
DATASET_ROOT="${DATASET_ROOT:?Set DATASET_ROOT to the ACT evaluation image directory}"
CALIB_NUM="${CALIB_NUM:-128}"
PROCESSOR="${PROCESSOR:-cv181x}"
BUILD_INT8="${BUILD_INT8:-0}"
BUILD_MIXED="${BUILD_MIXED:-0}"
INT8_SKIP_VALIDATION="${INT8_SKIP_VALIDATION:-0}"
MIXED_SKIP_VALIDATION="${MIXED_SKIP_VALIDATION:-0}"
MIXED_STRATEGY="${MIXED_STRATEGY:-sensitive}"

mkdir -p "${OUT_DIR}"

python3 "${REPO_ROOT}/deploy/cpp_cvi_sg2002/tools/make_cvi_calibration_npz.py" \
  --manifest "${MANIFEST}" \
  --dataset-root "${DATASET_ROOT}" \
  --params "${PARAMS}" \
  --out-dir "${OUT_DIR}/calib_npz" \
  --limit "${CALIB_NUM}"

SAMPLE_NPZ="${OUT_DIR}/calib_npz/calib_0000.npz"

model_transform.py \
  --model_name act_sg2002 \
  --model_def "${ONNX_MODEL}" \
  --input_shapes '[[1,3,224,224],[1,2],[1,32]]' \
  --output_names action \
  --test_input "${SAMPLE_NPZ}" \
  --test_result "${OUT_DIR}/act_sg2002_top_outputs.npz" \
  --mlir "${OUT_DIR}/act_sg2002.mlir"

model_deploy.py \
  --mlir "${OUT_DIR}/act_sg2002.mlir" \
  --chip "${PROCESSOR}" \
  --quantize BF16 \
  --test_input "${SAMPLE_NPZ}" \
  --test_reference "${OUT_DIR}/act_sg2002_top_outputs.npz" \
  --model "${OUT_DIR}/act_sg2002_bf16.cvimodel"

if [[ "${BUILD_INT8}" == "1" || "${BUILD_MIXED}" == "1" ]]; then
  run_calibration.py "${OUT_DIR}/act_sg2002.mlir" \
    --dataset "${OUT_DIR}/calib_npz" \
    --input_num "${CALIB_NUM}" \
    --chip "${PROCESSOR}" \
    -o "${OUT_DIR}/act_sg2002_calib.table"
fi

if [[ "${BUILD_INT8}" == "1" ]]; then
  int8_args=(
    --mlir "${OUT_DIR}/act_sg2002.mlir"
    --chip "${PROCESSOR}"
    --quantize INT8
    --calibration_table "${OUT_DIR}/act_sg2002_calib.table"
    --test_input "${SAMPLE_NPZ}"
    --test_reference "${OUT_DIR}/act_sg2002_top_outputs.npz"
    --model "${OUT_DIR}/act_sg2002_int8.cvimodel"
  )
  if [[ "${INT8_SKIP_VALIDATION}" == "1" ]]; then
    int8_args+=(--skip_validation)
  fi
  model_deploy.py "${int8_args[@]}"
fi

if [[ "${BUILD_MIXED}" == "1" ]]; then
  case "${MIXED_STRATEGY}" in
    sensitive)
      MIXED_BASENAME="act_sg2002_mixed_int8_bf16"
      ;;
    transformer_bf16)
      MIXED_BASENAME="act_sg2002_transformer_bf16_vision_int8"
      ;;
    *)
      MIXED_BASENAME="act_sg2002_${MIXED_STRATEGY}"
      ;;
  esac
  MIXED_QTABLE="${OUT_DIR}/${MIXED_BASENAME}.qtable"
  python3 "${REPO_ROOT}/deploy/cpp_cvi_sg2002/tools/make_mixed_quant_table.py" \
    --mlir "${OUT_DIR}/act_sg2002.mlir" \
    --out "${MIXED_QTABLE}" \
    --chip "${PROCESSOR}" \
    --mode BF16 \
    --strategy "${MIXED_STRATEGY}"

  mixed_args=(
    --mlir "${OUT_DIR}/act_sg2002.mlir"
    --chip "${PROCESSOR}"
    --quantize INT8
    --calibration_table "${OUT_DIR}/act_sg2002_calib.table"
    --quantize_table "${MIXED_QTABLE}"
    --test_input "${SAMPLE_NPZ}"
    --test_reference "${OUT_DIR}/act_sg2002_top_outputs.npz"
    --model "${OUT_DIR}/${MIXED_BASENAME}.cvimodel"
  )
  if [[ "${MIXED_SKIP_VALIDATION}" == "1" ]]; then
    mixed_args+=(--skip_validation)
  fi
  model_deploy.py "${mixed_args[@]}"
fi

echo "wrote:"
echo "  ${OUT_DIR}/act_sg2002_bf16.cvimodel"
if [[ "${BUILD_INT8}" == "1" ]]; then
  echo "  ${OUT_DIR}/act_sg2002_int8.cvimodel"
fi
if [[ "${BUILD_MIXED}" == "1" ]]; then
  echo "  ${OUT_DIR}/${MIXED_BASENAME}.cvimodel"
  echo "  ${OUT_DIR}/${MIXED_BASENAME}.qtable"
fi
