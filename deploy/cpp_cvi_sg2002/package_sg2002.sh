#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"
OSPROJ_ROOT="$(cd "${REPO_ROOT}/.." && pwd)"

DEFAULT_MILKV_TOOLCHAIN="${OSPROJ_ROOT}/toolchains/milkv-host-tools/gcc/riscv64-linux-musl-x86_64"
DEFAULT_TPU_SDK="${OSPROJ_ROOT}/toolchains/tpu-sdk-sg200x"
DEFAULT_MODEL="${REPO_ROOT}/artifacts/sg2002_cvimodel/act_sg2002_decoder_last_linear2_bf16.cvimodel"

TPU_SDK_ROOT="${TPU_SDK_ROOT:-${DEFAULT_TPU_SDK}}"
SG2002_TOOLCHAIN_PREFIX="${SG2002_TOOLCHAIN_PREFIX:-${DEFAULT_MILKV_TOOLCHAIN}/bin/riscv64-unknown-linux-musl-}"
OUT_DIR="${OUT_DIR:-${REPO_ROOT}/dist/sg2002-act-min}"
MODEL_SRC="${MODEL_SRC:-${DEFAULT_MODEL}}"

BIN_SRC="${REPO_ROOT}/bin/sg2002/act_cvi_infer"
[[ -x "${BIN_SRC}" ]] || {
  echo "missing ${BIN_SRC}, build first with deploy/cpp_cvi_sg2002/build_sg2002.sh" >&2
  exit 1
}
[[ -f "${MODEL_SRC}" ]] || {
  echo "missing model: ${MODEL_SRC}" >&2
  exit 1
}

mkdir -p "${OUT_DIR}/bin" "${OUT_DIR}/lib" "${OUT_DIR}/models" "${OUT_DIR}/config" "${OUT_DIR}/data"
cp "${BIN_SRC}" "${OUT_DIR}/bin/"

copy_lib() {
  local src="$1"
  local dst_name="${2:-$(basename "${src}")}"
  [[ -e "${src}" ]] || {
    echo "missing library: ${src}" >&2
    exit 1
  }
  cp -L "${src}" "${OUT_DIR}/lib/${dst_name}"
}

copy_lib "${TPU_SDK_ROOT}/lib/libcviruntime.so"
copy_lib "${TPU_SDK_ROOT}/lib/libcvikernel.so"
copy_lib "${TPU_SDK_ROOT}/lib/libcvimath.so"
if [[ -e "${TPU_SDK_ROOT}/lib/libz.so.1" ]]; then
  copy_lib "${TPU_SDK_ROOT}/lib/libz.so.1"
elif [[ -e "${TPU_SDK_ROOT}/lib/libz.so.1.2.11" ]]; then
  copy_lib "${TPU_SDK_ROOT}/lib/libz.so.1.2.11" "libz.so.1"
fi

copy_lib "$("${SG2002_TOOLCHAIN_PREFIX}g++" -print-file-name=libstdc++.so.6)"
copy_lib "$("${SG2002_TOOLCHAIN_PREFIX}g++" -print-file-name=libgcc_s.so.1)"
if "${SG2002_TOOLCHAIN_PREFIX}g++" -print-sysroot >/dev/null 2>&1; then
  SG2002_SYSROOT="$("${SG2002_TOOLCHAIN_PREFIX}g++" -print-sysroot)"
  copy_lib "${SG2002_SYSROOT}/lib/ld-musl-riscv64v0p7_xthead.so.1"
  copy_lib "${SG2002_SYSROOT}/usr/lib64v0p7_xthead/lp64d/libc.so"
fi

cp "${MODEL_SRC}" "${OUT_DIR}/models/"
qtable="${MODEL_SRC%.cvimodel}.qtable"
[[ -f "${qtable}" ]] && cp "${qtable}" "${OUT_DIR}/models/"

cp "${REPO_ROOT}/config/act_params.json" "${OUT_DIR}/config/"
cp "${REPO_ROOT}/data/eval_manifest.csv" "${OUT_DIR}/data/"
if [[ -d "${REPO_ROOT}/data/videos" ]]; then
  cp -a "${REPO_ROOT}/data/videos" "${OUT_DIR}/data/"
fi

cp "${SCRIPT_DIR}/run_sg2002.sh" "${OUT_DIR}/"
chmod +x "${OUT_DIR}/run_sg2002.sh"

echo "wrote ${OUT_DIR}"
