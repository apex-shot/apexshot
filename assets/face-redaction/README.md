# Face redaction model

ApexShot bundles one ONNX face detector for video redaction: YuNet, the
2026may export of the model in the OpenCV model zoo, pinned at upstream commit
`48b10fa505aeb51fbd127fc60a5c660040e823b7`:

<https://github.com/opencv/opencv_zoo/tree/48b10fa505aeb51fbd127fc60a5c660040e823b7/models/face_detection_yunet>

- Upstream file: `models/face_detection_yunet/face_detection_yunet_2026may.onnx`
  from that revision (GitHub LFS).
- Upstream model SHA-256: `ebafce4e3c118d6554634be5c27ab333b4c047a9a8c3faf1d7cf93101c22f0f0`
- Bundled model SHA-256: `ebafce4e3c118d6554634be5c27ab333b4c047a9a8c3faf1d7cf93101c22f0f0`
- License SHA-256: `c83b8120c50ccbd4c4f96edf53141bdd566ebb8f8e9227e415326aa1b1aba958`
- Size: 229,738 bytes.
- License: MIT, copyright Shiqi Yu, reproduced in `LICENSE` next to this file.

The bundled file is byte-for-byte the upstream export. No graph patch is
needed: RTen 0.24 loads and runs the 2026may graph as published.

## Input

The model is fully convolutional. Its expected input is a single `input` node
in NCHW layout, `[1, 3, height, width]`, in BGR channel order with values in
`0..=255` (no mean subtraction, no scaling).

ApexShot feeds it the frame it already decodes for the face scan: the source
scaled down so the long side is at most 1280 pixels, aspect preserved, with
both dimensions rounded to even numbers. Before inference the image is padded
on the bottom and right with black up to the next multiple of 32 in each
direction, because the network's output grid assumes that divisibility; the
decoder maps detections back through that padding. A 1920x1080 recording is
decoded as 1280x720 and padded to 1280x736; a 1920x1200 recording decodes as
1280x800 and needs no padding.

## Output decoding

Twelve outputs describe three strides (`8`, `16`, `32`): `cls_*`, `obj_*`,
`bbox_*` and `kps_*`, each shaped `[1, N, C]` with `N = (height / stride) *
(width / stride)`. ApexShot scores each cell as `sqrt(clamp(cls, 0, 1) *
clamp(obj, 0, 1))`, keeps cells at or above 0.60, converts the box as
`center = (cell + bbox_xy) * stride` and `size = exp(bbox_wh) * stride`, then
merges with intersection-over-union NMS at 0.30. Keypoints are ignored. This is
the same decode OpenCV's face detector uses for this model.

## Runtime

The detector runs locally through the bundled RTen runtime. Frames are not
uploaded, no Python or network service is involved, and the model is loaded only
when a scan runs.

## Private-text scanning

The video redaction panel can also scan for private text. It samples frames
twice a second and reads them with the PP-OCRv6 tiny models bundled under
`assets/text-redaction/` (see that directory's README for provenance, the exact
configuration and the Apache-2.0 licence). Text is recognized locally: frames
are decoded through a pipe, never uploaded, and no network service sees them.
Nothing is downloaded at scan time.

The scanner masks only the patterns it knows: email addresses, phone numbers,
payment card numbers (Luhn-checked), IBANs (mod-97 checked), IPv4 and IPv6
addresses, API keys and tokens, the value after a password/secret/token label,
and `@handles`. Ordinary prose is left alone. Recognition is not perfect: small
or low-contrast text can be missed, and OCR can misread a character so a value
no longer matches. The scan also skips frames whose thumbnail has not changed,
so a value that appears and disappears between samples can be missed. Always
review a redacted export; manual masks remain available for anything the scan
misses.

## Training data

The published WIDER FACE evaluation numbers for this model (0.8844 / 0.8656 /
0.7503 easy/medium/hard average precision) come from training on the WIDER FACE
dataset. The dataset itself is distributed under Creative Commons BY-NC-ND
("non-commercial, no derivatives"), while the model's own directory is
explicitly licensed MIT by its author. The MIT weights license is the operative
one for redistribution, and the previously bundled detector was trained on the
same dataset, so this is not a new exposure. A packaging policy that also
requires commercially licensed training data would need legal review.

## Limits

The model detects visible faces in each sampled frame; it does not recognize or
verify a person's identity. Small, occluded, profile, blurred, or unusual-angle
faces can be missed, and non-face regions can occasionally be detected. The scan
samples at ten frames per second and fills short gaps heuristically, so every
redacted export still needs user review. Manual masks remain available for
anything the detector misses.

Binary distributions that include the model must also include `LICENSE`.
