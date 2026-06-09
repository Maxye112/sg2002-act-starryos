#!/usr/bin/env python3
import argparse
import re
from collections import Counter
from pathlib import Path


LOC_DEF_RE = re.compile(r'#loc(\d+) = loc\("([^"]+)"\)')
OP_RE = re.compile(r'"(top\.[^"]+)".*loc\(#loc(\d+)\)')
ATTN_RE = re.compile(r"/(self_attn|multihead_attn)/")


def parse_mlir(path: Path):
    text = path.read_text(encoding="utf-8")
    locs = dict(LOC_DEF_RE.findall(text))
    ops = []
    for line in text.splitlines():
        match = OP_RE.search(line)
        if not match:
            continue
        op_type, loc_id = match.group(1), match.group(2)
        if op_type == "top.Weight":
            continue
        name = locs.get(loc_id)
        if name:
            ops.append((name, op_type))
    return ops


def select_sensitive_ops(ops):
    selected = []
    seen = set()
    reason_counts = Counter()

    def add(name, reason):
        if name in seen:
            return
        seen.add(name)
        selected.append(name)
        reason_counts[reason] += 1

    for name, op_type in ops:
        if op_type == "top.LayerNorm":
            add(name, "layer_norm")
        elif op_type == "top.Softmax":
            add(name, "softmax")
        elif ATTN_RE.search(name) and name.endswith(("MatMul_3_output_0_MatMul", "MatMul_3_output_0")):
            add(name, "attention_score_matmul")
        elif ATTN_RE.search(name) and name.endswith(("Mul_1_output_0_Mul", "Mul_1_output_0")):
            add(name, "attention_score_scale")
        elif name == "action_Add" or "action_head" in name:
            add(name, "action_head")

    return selected, reason_counts


def select_transformer_ops(ops):
    selected = []
    seen = set()
    reason_counts = Counter()

    def add(name, reason):
        if name in seen:
            return
        seen.add(name)
        selected.append(name)
        reason_counts[reason] += 1

    for name, op_type in ops:
        if op_type == "top.Input":
            continue
        if name.startswith("/encoder/") or name.startswith("/decoder/"):
            add(name, "transformer")
        elif name == "action_Add" or "action_head" in name:
            add(name, "action_head")

    return selected, reason_counts


def select_decoder_ops(ops):
    selected = []
    seen = set()
    reason_counts = Counter()

    def add(name, reason):
        if name in seen:
            return
        seen.add(name)
        selected.append(name)
        reason_counts[reason] += 1

    for name, op_type in ops:
        if op_type == "top.Input":
            continue
        if name.startswith("/decoder/"):
            add(name, "decoder")
        elif name == "action_Add" or "action_head" in name:
            add(name, "action_head")

    return selected, reason_counts


def select_decoder_plus_encoder_sensitive_ops(ops):
    selected, reason_counts = select_decoder_ops(ops)
    seen = set(selected)

    for name, op_type in ops:
        if name in seen or not name.startswith("/encoder/"):
            continue
        keep = (
            op_type in {"top.LayerNorm", "top.Softmax"}
            or (ATTN_RE.search(name) and name.endswith(("MatMul_3_output_0_MatMul", "MatMul_3_output_0")))
            or (ATTN_RE.search(name) and name.endswith(("Mul_1_output_0_Mul", "Mul_1_output_0")))
        )
        if keep:
            selected.append(name)
            seen.add(name)
            reason_counts["encoder_sensitive"] += 1

    return selected, reason_counts


def select_decoder_tail_ops(ops):
    selected = []
    seen = set()
    reason_counts = Counter()
    tail_re = re.compile(r"^/decoder/(layers\.[23]/|norm/)")

    def add(name, reason):
        if name in seen:
            return
        seen.add(name)
        selected.append(name)
        reason_counts[reason] += 1

    for name, op_type in ops:
        if op_type == "top.Input":
            continue
        if tail_re.search(name):
            add(name, "decoder_tail")
        elif name == "action_Add" or "action_head" in name:
            add(name, "action_head")

    return selected, reason_counts


def select_decoder_last_ops(ops):
    selected = []
    seen = set()
    reason_counts = Counter()
    last_re = re.compile(r"^/decoder/(layers\.3/|norm/)")

    def add(name, reason):
        if name in seen:
            return
        seen.add(name)
        selected.append(name)
        reason_counts[reason] += 1

    for name, op_type in ops:
        if op_type == "top.Input":
            continue
        if last_re.search(name):
            add(name, "decoder_last")
        elif name == "action_Add" or "action_head" in name:
            add(name, "action_head")

    return selected, reason_counts


def select_decoder_last_plus_sensitive_ops(ops):
    selected, reason_counts = select_sensitive_ops(ops)
    seen = set(selected)
    last_re = re.compile(r"^/decoder/(layers\.3/|norm/)")

    for name, op_type in ops:
        if name in seen or op_type == "top.Input":
            continue
        if last_re.search(name):
            selected.append(name)
            seen.add(name)
            reason_counts["decoder_last"] += 1

    return selected, reason_counts


def select_decoder_last_ffn_ops(ops):
    selected = []
    seen = set()
    reason_counts = Counter()
    patterns = (
        "/decoder/layers.3/norm3/",
        "/decoder/layers.3/linear1/",
        "/decoder/layers.3/Mul_1_output_0_GELU",
        "/decoder/layers.3/linear2/",
        "/decoder/layers.3/Add_5_output_0_Add",
        "/decoder/norm/",
    )

    def add(name, reason):
        if name in seen:
            return
        seen.add(name)
        selected.append(name)
        reason_counts[reason] += 1

    for name, op_type in ops:
        if op_type == "top.Input":
            continue
        if any(name.startswith(pattern) for pattern in patterns):
            add(name, "decoder_last_ffn")
        elif name == "action_Add" or "action_head" in name:
            add(name, "action_head")

    return selected, reason_counts


def select_decoder_last_linear2_ops(ops):
    selected = []
    seen = set()
    names = {
        "/decoder/layers.3/linear2/Add_output_0_Add",
        "/decoder/layers.3/Add_5_output_0_Add",
        "/decoder/norm/LayerNormalization_output_0_LayerNormalization",
        "action_Add",
    }
    reason_counts = Counter()

    for name, op_type in ops:
        if op_type == "top.Input" or name not in names or name in seen:
            continue
        seen.add(name)
        selected.append(name)
        reason_counts["decoder_last_linear2"] += 1

    return selected, reason_counts


def select_final_norm_action_ops(ops):
    selected = []
    seen = set()
    names = {
        "/decoder/norm/LayerNormalization_output_0_LayerNormalization",
        "action_Add",
    }
    reason_counts = Counter()

    for name, op_type in ops:
        if op_type == "top.Input" or name not in names or name in seen:
            continue
        seen.add(name)
        selected.append(name)
        reason_counts["final_norm_action"] += 1

    return selected, reason_counts


def select_decoder_tail_plus_sensitive_ops(ops):
    selected, reason_counts = select_sensitive_ops(ops)
    seen = set(selected)
    tail_re = re.compile(r"^/decoder/(layers\.[23]/|norm/)")

    for name, op_type in ops:
        if name in seen or op_type == "top.Input":
            continue
        if tail_re.search(name):
            selected.append(name)
            seen.add(name)
            reason_counts["decoder_tail"] += 1

    return selected, reason_counts


def main():
    parser = argparse.ArgumentParser(
        description="Generate a TPU-MLIR mixed precision qtable for ACT on CV181x/SG2002."
    )
    parser.add_argument("--mlir", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--mode", default="BF16")
    parser.add_argument("--chip", default="cv181x")
    parser.add_argument(
        "--strategy",
        choices=[
            "sensitive",
            "decoder_bf16",
            "decoder_bf16_encoder_sensitive",
            "decoder_last_bf16",
            "decoder_last_ffn_bf16",
            "decoder_last_linear2_bf16",
            "decoder_last_bf16_sensitive",
            "final_norm_action_bf16",
            "decoder_tail_bf16",
            "decoder_tail_bf16_sensitive",
            "transformer_bf16",
        ],
        default="sensitive",
        help=(
            "sensitive: keep ActionHead, LayerNorm, Softmax and attention score ops as BF16. "
            "decoder_bf16: keep decoder plus ActionHead as BF16. "
            "decoder_bf16_encoder_sensitive: keep decoder plus encoder sensitive ops as BF16. "
            "decoder_last_bf16: keep decoder layer 3, decoder norm and ActionHead as BF16. "
            "decoder_last_ffn_bf16: keep final decoder FFN, decoder norm and ActionHead as BF16. "
            "decoder_last_linear2_bf16: keep final decoder linear2, residual, decoder norm and ActionHead as BF16. "
            "decoder_last_bf16_sensitive: keep decoder last plus all sensitive ops as BF16. "
            "final_norm_action_bf16: keep final decoder norm and ActionHead as BF16. "
            "decoder_tail_bf16: keep decoder layers 2-3, decoder norm and ActionHead as BF16. "
            "decoder_tail_bf16_sensitive: keep decoder tail plus all sensitive ops as BF16. "
            "transformer_bf16: keep the full encoder/decoder transformer trunk plus ActionHead as BF16."
        ),
    )
    args = parser.parse_args()
    

    ops = parse_mlir(args.mlir)
    if args.strategy == "sensitive":
        selected, reason_counts = select_sensitive_ops(ops)
    elif args.strategy == "decoder_bf16":
        selected, reason_counts = select_decoder_ops(ops)
    elif args.strategy == "decoder_bf16_encoder_sensitive":
        selected, reason_counts = select_decoder_plus_encoder_sensitive_ops(ops)
    elif args.strategy == "decoder_last_bf16":
        selected, reason_counts = select_decoder_last_ops(ops)
    elif args.strategy == "decoder_last_ffn_bf16":
        selected, reason_counts = select_decoder_last_ffn_ops(ops)
    elif args.strategy == "decoder_last_linear2_bf16":
        selected, reason_counts = select_decoder_last_linear2_ops(ops)
    elif args.strategy == "decoder_last_bf16_sensitive":
        selected, reason_counts = select_decoder_last_plus_sensitive_ops(ops)
    elif args.strategy == "final_norm_action_bf16":
        selected, reason_counts = select_final_norm_action_ops(ops)
    elif args.strategy == "decoder_tail_bf16":
        selected, reason_counts = select_decoder_tail_ops(ops)
    elif args.strategy == "decoder_tail_bf16_sensitive":
        selected, reason_counts = select_decoder_tail_plus_sensitive_ops(ops)
    else:
        selected, reason_counts = select_transformer_ops(ops)
    if not selected:
        raise SystemExit(f"no mixed precision ops matched in {args.mlir}")

    args.out.parent.mkdir(parents=True, exist_ok=True)
    with args.out.open("w", encoding="utf-8") as f:
        f.write("# ACT SG2002 mixed quantization table\n")
        f.write(f"# chip: {args.chip}\n")
        f.write(f"# strategy: {args.strategy}\n")
        f.write("# default deployment mode: INT8\n")
        f.write(f"# sensitive layers kept as: {args.mode}\n")
        f.write("# op_name   quantize_mode\n")
        for name in selected:
            f.write(f"{name} {args.mode}\n")

    print(f"wrote {len(selected)} mixed precision entries to {args.out}")
    for reason, count in sorted(reason_counts.items()):
        print(f"  {reason}: {count}")


if __name__ == "__main__":
    main()
