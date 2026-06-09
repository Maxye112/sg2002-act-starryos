#!/usr/bin/env python3
import argparse
import csv
import json
from pathlib import Path

import numpy as np
from PIL import Image


def preprocess_image(path: Path, mean, std):
    img = Image.open(path).convert("RGB").resize((224, 224), Image.BILINEAR)
    arr = np.asarray(img, dtype=np.float32) / 255.0
    arr = (arr - np.asarray(mean, dtype=np.float32)) / np.asarray(std, dtype=np.float32)
    return np.transpose(arr, (2, 0, 1))[None, ...].astype(np.float32)


def normalize_state(state, q01, q99):
    state = np.asarray(state, dtype=np.float32)
    q01 = np.asarray(q01, dtype=np.float32)
    q99 = np.asarray(q99, dtype=np.float32)
    denom = np.maximum(q99 - q01, 1e-8)
    return (2.0 * (state - q01) / denom - 1.0)[None, :].astype(np.float32)


def load_manifest(path: Path):
    with path.open("r", newline="", encoding="utf-8") as f:
        yield from csv.DictReader(f)


def field(row, *names):
    for name in names:
        if name in row:
            return row[name]
    raise KeyError(names[0])


def pick_representative(rows, limit, eps):
    left, right, straight = [], [], []
    for row in rows:
        gt_left = float(field(row, "gt_left", "gt_left_vel"))
        gt_right = float(field(row, "gt_right", "gt_right_vel"))
        diff = gt_left - gt_right
        if diff < -eps:
            left.append(row)
        elif diff > eps:
            right.append(row)
        else:
            straight.append(row)

    groups = [straight, left, right]
    selected = []
    idx = [0, 0, 0]
    while len(selected) < limit and any(idx[i] < len(groups[i]) for i in range(3)):
        for i, group in enumerate(groups):
            if len(selected) >= limit:
                break
            if idx[i] < len(group):
                selected.append(group[idx[i]])
                idx[i] += 1
    return selected


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--manifest", type=Path, required=True)
    parser.add_argument("--dataset-root", type=Path, required=True)
    parser.add_argument("--params", type=Path, required=True)
    parser.add_argument("--out-dir", type=Path, required=True)
    parser.add_argument("--limit", type=int, default=128)
    parser.add_argument("--turn-eps", type=float, default=0.005)
    args = parser.parse_args()

    params = json.loads(args.params.read_text(encoding="utf-8"))
    rows = list(load_manifest(args.manifest))
    selected = pick_representative(rows, args.limit, args.turn_eps)

    args.out_dir.mkdir(parents=True, exist_ok=True)
    latent = np.asarray(params["latent"], dtype=np.float32)[None, :]
    list_lines = []
    for i, row in enumerate(selected):
        image_path = Path(row["image_path"])
        if not image_path.is_absolute():
            image_path = args.dataset_root / image_path
        state = normalize_state(
            [float(row["state_left"]), float(row["state_right"])],
            params["state_q01"],
            params["state_q99"],
        )
        image = preprocess_image(image_path, params["image_mean"], params["image_std"])
        out_path = args.out_dir / f"calib_{i:04d}.npz"
        np.savez(out_path, image=image, state=state, latent=latent)
        list_lines.append(str(out_path))

    (args.out_dir / "calib_list.txt").write_text("\n".join(list_lines) + "\n", encoding="utf-8")
    print(f"wrote {len(selected)} calibration npz files to {args.out_dir}")


if __name__ == "__main__":
    main()
