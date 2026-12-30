"""Optional offline mask probe; no project edits, external images or downloads.

Usage: python vision_probe.py LOCAL_SAM2_DIRECTORY [--device cuda]
Requires transformers with Sam2Model, torch, torchvision, Pillow, numpy, scipy.
GPU use is opt-in. The boxes and clicks are deliberately supplied, not inferred.
"""
import argparse
import io
import json
import re

import numpy as np
import torch
from PIL import Image, ImageDraw, ImageFilter
from scipy.ndimage import binary_dilation, binary_erosion, binary_fill_holes, label, uniform_filter
from transformers import AutoProcessor, Sam2Model


# Right half of each outline, approximate prompt box, positive clicks, negative click.
CASES = {
    'tee': ([(328, 200), (371, 182), (396, 130), (507, 163), (621, 358),
             (520, 405), (470, 300), (485, 746), (328, 750)],
            [24, 120, 630, 760], [[325, 333], [105, 325], [553, 325]], None),
    'hoodie': ([(328, 48), (380, 54), (422, 108), (424, 188), (499, 239),
                (577, 430), (616, 807), (536, 835), (464, 435), (482, 744), (328, 746)],
               [30, 34, 625, 850], [[328, 350], [119, 588], [539, 588]], [328, 150]),
    'pants': ([(328, 80), (467, 80), (510, 235), (560, 830), (427, 845), (328, 340)],
              [88, 70, 570, 855], [[328, 180], [190, 660], [455, 660]], [328, 700]),
}


def controls(name, side):
    target = Image.new('L', (656, 900))
    draw = ImageDraw.Draw(target)
    draw.polygon(side + [(656 - x, y) for x, y in reversed(side)], fill=255)
    if name == 'hoodie':
        draw.ellipse([276, 95, 380, 211], fill=0)
    t = np.asarray(target) > 0
    y, x = np.indices(t.shape)
    rng = np.random.default_rng(42)
    fg = 67 + 18 * np.sin(x / 20) + 18 * np.cos(y / 55)
    for bg in (240, 130 + 67 * np.sin(x / 90 + y / 120), 80 + 24 * np.cos(x / 30)):
        a = np.where(t, fg, bg) + rng.normal(0, 5, t.shape)
        rgb = np.stack([a, a + 6 * t, a + 23 * t], axis=2).clip(0, 255).astype('uint8')
        yield Image.fromarray(rgb).filter(ImageFilter.GaussianBlur(1)), t


def threshold(image):
    regions, count = label(np.asarray(image.convert('L')) < 150)
    if not count:
        return regions > 0
    return binary_fill_holes(regions == np.bincount(regions.ravel())[1:].argmax() + 1)


def refine(image, mask):
    # Match the pilot's JPEG round trip for the local colour stage only.
    data = io.BytesIO()
    image.save(data, format='JPEG', quality=75)
    rgb = np.asarray(Image.open(data), dtype=float)

    def avg(a):
        return uniform_filter(a, size=(31, 31, 1))

    def estimate(region):
        support = binary_erosion(region, iterations=5)[:, :, None].astype(float)
        weight = avg(support)
        return avg(rgb * support) / np.maximum(1e-8, weight), weight[:, :, 0] > .035

    fg, fg_ok = estimate(mask)
    bg, bg_ok = estimate(~mask)
    band = binary_dilation(mask, iterations=6) ^ binary_erosion(mask, iterations=6)
    use = band & fg_ok & bg_ok & (np.linalg.norm(fg - bg, axis=2) > 28)
    closer = ((rgb - fg) ** 2).sum(2) < ((rgb - bg) ** 2).sum(2)
    return np.where(use, closer, mask)


def scores(mask, target):
    def edge(a):
        return a ^ binary_erosion(a)

    def recall(a, b):
        return (edge(a) & binary_dilation(edge(b), iterations=2)).sum() / max(1, edge(a).sum())

    p, r = recall(mask, target), recall(target, mask)
    return [(mask & target).sum() / (mask | target).sum(), 2 * p * r / max(1e-8, p + r)]


def box_predictor(path, device):
    from transformers import AutoModelForImageTextToText
    processor = AutoProcessor.from_pretrained(path, local_files_only=True)
    model = AutoModelForImageTextToText.from_pretrained(
        path, dtype=torch.bfloat16 if device == 'cuda' else torch.float32,
        use_safetensors=True, local_files_only=True).eval().to(device)

    def locate(img):
        prompt = ('Locate the whole clothing item. Return only JSON {"bbox_2d":[xmin,ymin,xmax,ymax]} '
                  'bounding the entire garment including sleeves, normalized from 0 to 1000.')
        msg = [{'role': 'user', 'content': [{'type': 'image', 'image': img},
                                            {'type': 'text', 'text': prompt}]}]
        q = processor.apply_chat_template(msg, tokenize=True, add_generation_prompt=True,
                                          return_dict=True, return_tensors='pt').to(device)
        out = model.generate(**q, max_new_tokens=60, do_sample=False)
        text = processor.decode(out[0, q.input_ids.shape[1]:], skip_special_tokens=True)
        match = re.search(r'\[\s*(\d+),\s*(\d+),\s*(\d+),\s*(\d+)\s*\]', text)
        if not match:
            raise ValueError('Missing box; cannot report a complete run')
        box = [int(x) * s / 1000 for x, s in zip(match.groups(), img.size * 2)]
        if not (0 <= box[0] < box[2] <= img.width and 0 <= box[1] < box[3] <= img.height):
            raise ValueError('Invalid box; cannot report a complete run')
        return box
    return locate


@torch.inference_mode()
def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('model')
    parser.add_argument('--device', choices=['cpu', 'cuda'], default='cpu')
    parser.add_argument('--qwen', help='Local Qwen3-VL-2B-Instruct directory for automatic boxes')
    args = parser.parse_args()
    torch.set_num_threads(2)
    proc = AutoProcessor.from_pretrained(args.model, local_files_only=True)
    model = Sam2Model.from_pretrained(args.model, local_files_only=True, use_safetensors=True)
    model.eval().to(args.device)

    def predict(image, box, **kwargs):
        batch = proc(images=image, input_boxes=[[box]], return_tensors='pt', **kwargs).to(args.device)
        out = model(**batch, multimask_output=True)
        masks = proc.post_process_masks(out.pred_masks.cpu(), batch['original_sizes'].cpu())[0][0]
        return masks[int(out.iou_scores.flatten().argmax())].numpy() > 0

    locate = box_predictor(args.qwen, args.device) if args.qwen else None
    methods = ['threshold', 'broad', 'guided', 'guided_refined']
    if locate:
        methods.extend(['automatic', 'automatic_refined'])
    rows = {}
    for name, (side, box, clicks, negative) in CASES.items():
        pts = clicks + ([negative] if negative else [])
        labels = [1] * len(clicks) + ([0] if negative else [])
        for i, (img, target) in enumerate(controls(name, side)):
            broad = predict(img, [0.05 * img.width, 18, 0.95 * img.width, 882])
            guided = predict(img, box, input_points=[[pts]], input_labels=[[labels]])
            masks = [threshold(img), broad, guided, refine(img, guided)]
            if locate:
                automatic = predict(img, locate(img))
                masks.extend([automatic, refine(img, automatic)])
            rows[f'{name}-{i}'] = [scores(m, target) for m in masks]
    print(json.dumps({'metrics': ['iou', 'boundary_f1_l1_2px'],
                      'methods': methods,
                      'rows': rows, 'mean': np.mean(list(rows.values()), axis=0).tolist()}))


if __name__ == '__main__':
    main()
