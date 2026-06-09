#!/usr/bin/env bash
# Build StarryOS for SG2002 after applying patches/ onto an upstream checkout.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
KERNEL_DIR="${STARRYSOS_KERNEL:-${ROOT}/kernel/starryos-sg2002-dev}"
OSPROJ_ROOT="$(cd "${ROOT}/.." && pwd)"
DEFAULT_MILKV_TOOLCHAIN="${OSPROJ_ROOT}/toolchains/milkv-host-tools/gcc/riscv64-linux-musl-x86_64"
TOOLCHAIN_BIN="${MILKV_TOOLCHAIN:-${DEFAULT_MILKV_TOOLCHAIN}}/bin"

if [[ ! -d "${KERNEL_DIR}" ]]; then
  echo "missing kernel tree: ${KERNEL_DIR}" >&2
  echo "clone upstream StarryOS, then apply patches/ (see patches/README.md)" >&2
  exit 1
fi

if [[ ! -x "${TOOLCHAIN_BIN}/riscv64-unknown-linux-musl-gcc" ]]; then
  echo "missing Milk-V toolchain under: ${TOOLCHAIN_BIN}" >&2
  echo "set MILKV_TOOLCHAIN to your riscv64-linux-musl-x86_64 install" >&2
  exit 1
fi

export PATH="${TOOLCHAIN_BIN}:${PATH}"
export RUSTUP_TOOLCHAIN="${RUSTUP_TOOLCHAIN:-nightly-2025-12-12-x86_64-unknown-linux-gnu}"

cd "${KERNEL_DIR}"
make sg2002 MEM="${MEM:-254M}" "$@"

echo "Artifacts:"
ls -lh "${KERNEL_DIR}/StarryOS_sg2002.bin" "${KERNEL_DIR}/StarryOS_sg2002.elf"
