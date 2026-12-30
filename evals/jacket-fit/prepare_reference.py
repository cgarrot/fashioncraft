"""Prepare two local flat JPEG cutouts on white, without estimating physical scale.

    python3 -B evals/jacket-fit/prepare_reference.py --front front.jpg --back back.jpg --out case

Requires Pillow and NumPy. For local Qwen3-VL + SAM 2.1 inference, append
``--gpu --qwen QWEN_DIR --sam SAM_DIR`` (CUDA, torch, Transformers, safetensors).
No network lookup. Missing/rejected predictions fall back to the CPU cutout
with a quality flag. Use a new or empty output directory.

stdout = case.json. Check each view's status before using its evidence. Coordinates
are EXIF-oriented pixel centres, zero-based x right / y down, inclusive bounds.
contour_px is a sampled clockwise outer boundary, implicitly closed. Widths count
pixels between outer limits inclusive (including gaps); foreground_px excludes
gaps. Extrema use the first foreground pixel on ties. Nothing identifies anatomy,
construction, material lengths, or a calibrated or independently graded match.
For each accepted view: <view>-mask.png (including holes), <view>-crop.png
(tight RGB crop), <view>-overlay.png (cyan boundaries, red extrema).
"""

import argparse
import contextlib
import json
import os
from pathlib import Path
import sys

import numpy as np
from PIL import Image, ImageDraw, ImageFilter, ImageOps


MAX_JSON = 128 * 1024
MAX_PIXELS = 16_000_000


class BadMask(ValueError):
    """Only fixed, path-free quality codes belong here."""


def load_jpeg(path):
    with Image.open(path, formats=["JPEG"]) as source:
        if max(source.size) > 8192 or source.width * source.height > MAX_PIXELS:
            raise ValueError("image too large")
        image = ImageOps.exif_transpose(source).convert("RGB")
        image.info.clear()  # Do not propagate source metadata to the PNGs.
        return image


def white_cutout(image):
    gray = np.asarray(image.convert("L"))
    border = np.concatenate((gray[0], gray[-1], gray[:, 0], gray[:, -1]))
    background = int(np.median(border))
    if background < 230 or np.mean(border < background - 32) > 0.05:
        raise BadMask("nonwhite_border")
    # Intended for contrasting catalogue cutouts, not pale garments or scenes.
    return gray < background - 32


def main_component(mask):
    """Join overlapping horizontal runs in adjacent rows (4-connectivity)."""
    padded = np.pad(mask, ((0, 0), (1, 1)))
    transitions = padded[:, 1:] != padded[:, :-1]
    if np.count_nonzero(transitions) > 200_000:
        raise BadMask("fragmented_mask")
    parents, runs = [], []

    def root(i):
        while parents[i] != i:
            parents[i] = parents[parents[i]]
            i = parents[i]
        return i

    previous = []
    for y, row in enumerate(transitions):
        current = []
        j = 0
        for x0, x1 in np.flatnonzero(row).reshape(-1, 2).tolist():
            i = len(runs)
            runs.append((y, x0, x1))
            parents.append(i)
            current.append((x0, x1, i))
            while j < len(previous) and previous[j][1] <= x0:
                j += 1
            k = j
            while k < len(previous) and previous[k][0] < x1:
                parents[root(previous[k][2])] = i
                k += 1
        previous = current

    areas = {}
    for i, (_, x0, x1) in enumerate(runs):
        key = root(i)
        areas[key] = areas.get(key, 0) + x1 - x0
    if not areas:
        raise BadMask("empty_mask")
    largest = max(areas, key=areas.get)
    if areas[largest] < max(64, mask.size * 0.01):
        raise BadMask("small_mask")
    if areas[largest] > mask.size * 0.90:
        raise BadMask("oversized_mask")
    if areas[largest] < 0.95 * sum(areas.values()):
        raise BadMask("multiple_components")
    clean = np.zeros_like(mask)
    for i, (y, x0, x1) in enumerate(runs):
        if root(i) == largest:
            clean[y, x0:x1] = True
    if clean[[0, -1]].any() or clean[:, [0, -1]].any():
        raise BadMask("touches_frame")
    return clean


def contour(mask, start):
    """Moore-neighbour walk. The validated mask has a clear one-pixel border."""
    directions = ((1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1))
    x, y = start
    scan = 4  # west of the top-left foreground pixel
    points = []
    for _ in range(100_000):
        for step in range(8):
            i = (scan + step) % 8
            dx, dy = directions[i]
            if mask[y + dy, x + dx]:
                break
        else:
            raise BadMask("isolated_pixel")
        if len(points) > 1 and [x, y] == start and [x + dx, y + dy] == points[1]:
            break
        points.append([x, y])
        x, y = x + dx, y + dy
        scan = (i + 6 - i % 2) % 8
    else:
        raise BadMask("complex_contour")
    # Preserve sharp corners on simple shapes, then cap even very jagged masks.
    xy = np.asarray(points)
    turns = np.any(2 * xy != np.roll(xy, 1, axis=0) + np.roll(xy, -1, axis=0), axis=1)
    xy = xy[turns]
    if len(xy) < 3:
        raise BadMask("degenerate_contour")
    if len(xy) > 512:
        xy = xy[np.arange(512) * len(xy) // 512]
    return xy.tolist()


def geometry(mask):
    xs = np.flatnonzero(mask.any(axis=0))
    ys = np.flatnonzero(mask.any(axis=1))
    x0, x1 = int(xs[0]), int(xs[-1])
    y0, y1 = int(ys[0]), int(ys[-1])
    if min(x1 - x0, y1 - y0) < 4:
        raise BadMask("degenerate_mask")
    extrema = {
        "left": [x0, int(mask[:, x0].argmax())],
        "right": [x1, int(mask[:, x1].argmax())],
        "top": [int(mask[y0].argmax()), y0],
        "bottom": [int(mask[y1].argmax()), y1],
    }
    profile = []
    for y in np.linspace(y0, y1, min(65, len(ys)), dtype=int).tolist():
        row = np.flatnonzero(mask[y])
        left, right = int(row[0]), int(row[-1])
        profile.append({"y_px": y, "left_px": left, "right_px": right,
                        "width_px": right - left + 1, "foreground_px": len(row)})
    return {"bbox_xyxy": [x0, y0, x1, y1], "extrema_px": extrema,
            "area_px": int(mask.sum()), "contour_px": contour(mask, extrema["top"]),
            "width_profile": profile}


def parse_box(text, size):
    text = text.strip()
    if text.startswith('```json\n') and text.endswith('```'):
        text = text[8:-3].strip()
    box = json.loads(text)
    if isinstance(box, list) and len(box) == 1 and isinstance(box[0], dict):
        box = box[0]
    if isinstance(box, dict):
        box = box.get('bbox_2d')
    if not isinstance(box, list) or len(box) != 4 or any(type(v) is not int for v in box):
        raise ValueError("invalid box")
    x0, y0, x1, y1 = box
    if not (0 <= x0 < x1 <= 1000 and 0 <= y0 < y1 <= 1000):
        raise ValueError("invalid box")
    return [v * d / 1000 for v, d in zip(box, size * 2)]


def local_predictions(images, qwen, sam):
    """Local-only Transformers image inference. Load one model at a time."""
    if not qwen.is_dir() or not sam.is_dir():
        raise ValueError("missing local checkpoint")
    os.environ.update(HF_HUB_OFFLINE="1", TRANSFORMERS_OFFLINE="1", HF_HUB_DISABLE_TELEMETRY="1")
    import torch
    from transformers import AutoModelForImageTextToText, AutoProcessor, Sam2Model, Sam2Processor

    if not torch.cuda.is_available():
        raise RuntimeError("no CUDA")
    local = dict(local_files_only=True, trust_remote_code=False)
    qwen, sam = str(qwen), str(sam)
    prompt = ('Locate the whole clothing item. Return only JSON {"bbox_2d":[xmin,ymin,xmax,ymax]} '
              'bounding the entire garment including sleeves, normalized from 0 to 1000.')
    boxes = {}
    with torch.inference_mode():
        processor = AutoProcessor.from_pretrained(qwen, **local)
        dtype = torch.bfloat16 if torch.cuda.is_bf16_supported() else torch.float16
        model = AutoModelForImageTextToText.from_pretrained(
            qwen, **local, use_safetensors=True, dtype=dtype).to("cuda").eval()
        for name, image in images.items():
            messages = [{"role": "user", "content": [{"type": "image", "image": image},
                                                     {"type": "text", "text": prompt}]}]
            inputs = processor.apply_chat_template(messages, tokenize=True, add_generation_prompt=True,
                                                   return_dict=True, return_tensors="pt").to("cuda")
            tokens = model.generate(**inputs, max_new_tokens=64, do_sample=False)
            text = processor.decode(tokens[0, inputs["input_ids"].shape[1]:], skip_special_tokens=True)
            try:
                boxes[name] = parse_box(text, image.size)
            except ValueError:
                continue
        del model, processor, inputs, tokens
        torch.cuda.empty_cache()
        if not boxes:
            return {}
        processor = Sam2Processor.from_pretrained(sam, **local)
        model = Sam2Model.from_pretrained(sam, **local, use_safetensors=True).to("cuda").eval()
        predictions = {}
        for name, box in boxes.items():
            inputs = processor(images=images[name], input_boxes=[[box]], return_tensors="pt").to("cuda")
            result = model(**inputs, multimask_output=True)
            masks = processor.post_process_masks(result.pred_masks.cpu(), inputs["original_sizes"].cpu())[0]
            scores = result.iou_scores[0, 0]
            if torch.isfinite(scores).all() and torch.isfinite(result.pred_masks).all():
                from vision_probe import refine
                predictions[name] = refine(images[name], masks[0, int(scores.argmax())].numpy() > 0)
    return predictions


def checked_prediction(prediction, proxy):
    if prediction is None:
        raise BadMask("gpu_prediction_unavailable")
    if not isinstance(prediction, np.ndarray) or prediction.shape != proxy.shape or prediction.dtype != np.bool_:
        raise BadMask("invalid_gpu_mask")
    candidate = main_component(prediction)
    # Agreement with a white-background proxy is not independent accuracy.
    if (candidate & proxy).sum() < 0.9 * (candidate | proxy).sum():
        raise BadMask("gpu_mask_disagrees")
    # Global agreement can hide a lost tip or a filled opening. Reject changes
    # outside a small boundary band rather than silently accepting either one.
    radius = max(1, min(6, min(proxy.shape) // 200))
    for mask, other in ((candidate, proxy), (proxy, candidate)):
        nearby = Image.fromarray(other.astype(np.uint8)).filter(ImageFilter.MaxFilter(2 * radius + 1))
        if np.any(mask & (np.asarray(nearby) == 0)):
            raise BadMask("gpu_local_disagreement")
    return candidate


def prepare_view(image, prediction=None, gpu=False):
    flags = []
    view = {"width_px": image.width, "height_px": image.height, "status": "needs_input",
            "method": "cpu_white_background", "quality_flags": flags, "bbox_xyxy": None,
            "extrema_px": {}, "contour_px": [], "width_profile": []}
    try:
        mask = main_component(white_cutout(image))
        evidence = geometry(mask)
    except BadMask as error:
        flags.append(str(error))
        return view, None
    if gpu:
        try:
            candidate = checked_prediction(prediction, mask)
            evidence = geometry(candidate)
            mask = candidate
            view["method"] = "qwen3_vl_sam2"
        except BadMask as error:
            flags.extend(["cpu_fallback", str(error)])
    view.update(evidence, status="ok")
    return view, mask


def write_artifacts(out, name, image, view, mask):
    Image.fromarray(mask).save(out / f"{name}-mask.png")
    x0, y0, x1, y1 = view["bbox_xyxy"]
    image.crop((x0, y0, x1 + 1, y1 + 1)).save(out / f"{name}-crop.png")
    inside = mask.copy()
    inside[1:-1, 1:-1] &= mask[2:, 1:-1] & mask[:-2, 1:-1] & mask[1:-1, 2:] & mask[1:-1, :-2]
    overlay = image.copy()
    overlay.paste((0, 255, 255), mask=Image.fromarray(mask & ~inside))
    draw = ImageDraw.Draw(overlay)
    radius = max(2, min(image.size) // 250)
    for x, y in view["extrema_px"].values():
        draw.ellipse((x - radius, y - radius, x + radius, y + radius), fill="red")
    overlay.save(out / f"{name}-overlay.png")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    for name in ("front", "back", "out"):
        parser.add_argument("--" + name, required=True, type=Path)
    parser.add_argument("--gpu", action="store_true")
    parser.add_argument("--qwen", type=Path)
    parser.add_argument("--sam", type=Path)
    args = parser.parse_args()
    if args.gpu != (args.qwen is not None) or args.gpu != (args.sam is not None):
        parser.error("--gpu, --qwen and --sam must be supplied together")
    try:
        images = {name: load_jpeg(getattr(args, name)) for name in ("front", "back")}
    except (OSError, ValueError, Image.DecompressionBombError):
        sys.exit("Expected two readable JPEGs, at most 8192 px per side and 16 MP each")
    out = args.out
    out.mkdir(parents=True, exist_ok=True)
    if any(out.iterdir()):
        sys.exit("Output directory must be empty")
    predictions = {}
    if args.gpu:
        try:
            with contextlib.redirect_stdout(sys.stderr):
                predictions = local_predictions(images, args.qwen, args.sam)
        except Exception:
            # Optional dependencies/checkpoints may be absent. Never echo model text or paths.
            print("Local inference unavailable; using CPU cutouts", file=sys.stderr)
    views = {}
    for name, image in images.items():
        view, mask = prepare_view(image, predictions.get(name), args.gpu)
        views[name] = view
        if mask is not None:
            write_artifacts(out, name, image, view, mask)
    case = {"schema": "fashioncraft.reference-case/1", "views": views,
            "frame": "exif_oriented_pixels_xy_inclusive", "scale_status": "unknown",
            "independent_of_candidate": True, "independent_validation": "not_reviewed"}
    payload = (json.dumps(case, allow_nan=False, separators=(",", ":")) + "\n").encode("ascii")
    if len(payload) > MAX_JSON:
        sys.exit("Reference case exceeds JSON limit")
    (out / "case.json").write_bytes(payload)
    sys.stdout.buffer.write(payload)


if __name__ == "__main__":
    try:
        main()
    except OSError:
        sys.exit("Could not read or write local files")
