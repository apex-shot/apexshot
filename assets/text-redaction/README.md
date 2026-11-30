# Private-text scanning models

ApexShot bundles three files for the video redaction private-text scan: the
PP-OCRv6 tiny detection and recognition ONNX models and their character
dictionary. They are the ONNX conversions published by RapidOCR, pinned at the
immutable ModelScope tag `v3.10.0`:

- Detector:
  <https://www.modelscope.cn/models/RapidAI/RapidOCR/resolve/v3.10.0/onnx/PP-OCRv6/det/PP-OCRv6_det_tiny.onnx>
  - Upstream SHA-256: `f42c0fbd294d95eac1a550e131b277dac97462c8025fa4b6c3cec1b7894bd3d5`
  - Bundled SHA-256: `f42c0fbd294d95eac1a550e131b277dac97462c8025fa4b6c3cec1b7894bd3d5`
  - Size: 1,829,618 bytes.
- Recognizer:
  <https://www.modelscope.cn/models/RapidAI/RapidOCR/resolve/v3.10.0/onnx/PP-OCRv6/rec/PP-OCRv6_rec_tiny.onnx>
  - Upstream SHA-256: `e16e242de5937ad92609223f19bc2aff3727ee40b095f996907c24749bad251b`
  - Bundled SHA-256: `e16e242de5937ad92609223f19bc2aff3727ee40b095f996907c24749bad251b`
  - Size: 4,489,813 bytes.
- Dictionary:
  <https://www.modelscope.cn/models/RapidAI/RapidOCR/resolve/v3.10.0/paddle/PP-OCRv6/rec/PP-OCRv6_rec_tiny/ppocrv6_tiny_dict.txt>
  - Upstream SHA-256: `c5cbe34ef40c29c4df07ed012bf96569cb69a2d2a01a07027e9f13cb832bd9cd`
  - Bundled SHA-256: `c5cbe34ef40c29c4df07ed012bf96569cb69a2d2a01a07027e9f13cb832bd9cd`
  - Size: 27,156 bytes, 6,904 lines.
- License SHA-256: `cfc7749b96f63bd31c3c42b5c471bf756814053e847c10f3eb003417bc523d30`

The bundled files are byte-for-byte the pinned upstream files. RTen 0.24 loads
and runs both graphs as published; no ONNX graph patch and no custom operator is
needed.

## License

Apache License 2.0, reproduced in `LICENSE` next to this file. PaddleOCR's
PP-OCRv6 model card declares Apache License 2.0, and the RapidOCR repository and
the ModelScope model repository that publish these ONNX conversions are also
Apache-2.0. PaddleOCR does not itemise PP-OCRv6's training data in its model
card, so "Apache-2.0 per the publisher" is the strongest statement available.

Binary distributions that include these files must also include `LICENSE`.

## Runtime

Both models and the dictionary are compiled into the binary with
`include_bytes!`/`include_str!`; there is no runtime download for private-text
scanning, no Python, and no network service. RTen runs them locally on frames
decoded through an ffmpeg pipe. Frames never leave the device, and the models
are loaded only while a scan runs. The screenshot editor's OCR is separate and
does not use these files.

## Input and preprocessing

The detector is fully convolutional. Its input is a single node in NCHW layout,
`[1, 3, height, width]`, in RGB channel order normalised with the ImageNet mean
`[0.485, 0.456, 0.406]` and standard deviation `[0.229, 0.224, 0.225]` after
scaling to `0.0..=1.0`. ApexShot resizes each sampled frame so its longer side is
800 pixels, rounds both sides up to a multiple of 32 (1920x1200 becomes
800x512), and uses triangle resampling. The detector's probability map is
thresholded at 0.30; external contours are simplified and reduced to
minimum-area rectangles expanded by 6 pixels, then scaled back to frame pixels.
Boxes narrower than 8 pixels or shorter than 6 pixels are dropped.

Word and fragment boxes that share a baseline are joined into line boxes when
their vertical overlap is at least half the smaller height and the horizontal
gap is at most 1.2 times the taller height. Lines estimated at fewer than eight
characters are skipped, because no private value the matchers recognize fits in
one.

The recognizer takes `[N, 3, 48, width]` batches. Each line crop is converted to
luma, resized to 48 pixels high with the width scaled by the aspect ratio,
capped at 768 pixels and normalised with `(value / 255 - 0.5) / 0.5`. Crops are
sorted by width and run in batches of up to 64, padded on the right with zeros.
Decoding is CTC greedy with the class alphabet `[""] + dictionary + [" "]`;
repeats and blanks are collapsed. Each emitted character keeps the output
timesteps it covered so the scanner can turn it back into a character box.

## Limits

The scan samples two frames per second and skips frames whose thumbnail has not
changed, so a value that appears and disappears between samples can be missed.
Small, low-contrast, blurred or overlapping text can be missed, and OCR can
misread a character so a value no longer matches. Ordinary prose is left alone;
only the patterns the sensitive matchers know are masked. Always review a
redacted export; manual masks remain available for anything the scan misses.

Consecutive samples run two to four frames at a time on separate threads, with
one recognition batch per frame. Results are put back in sample order before
tracking, so the output does not depend on thread scheduling.
