# Windows export pipeline

The Windows video editor now compiles the shared editor from
`src/recording/editor/`, so its export uses the same ffmpeg pipeline as Linux:
`ffmpeg.rs`, `export_settings.rs`, `hardware_encode.rs`, and
`window/export_{flow,options,card}.rs`. The former Windows-only fork under
`windows-ui/src/video_editor/` is gone; its user-facing features live in the
shared code.

## Composition

One ffmpeg filter graph composes the export:

- Trim, cuts, per-piece speed, freezes, redaction masks, zoom/crop and
  motion-blur samples are placed in the graph before composition.
- The background fill, wallpaper, padding and rounded card mask frame the
  video rect on the output canvas.
- Recorded cursor frames are streamed into the graph as raw RGBA; click
  effects, cursor styles and redactions stay on the shared model.
- Sound is muxed from the shared `SoundPlan` after the video finishes.
- On Windows, the export pass also composites the camera layer
  (`webcam_export.rs`): the finished video is decoded, the shared layout
  renderer draws the bubble, split, cutout with its person matte, silence
  hide, camera delay, zoom shrink and motion-blur trail, and the result is
  re-encoded with the chosen codec and the original audio copied through.
  The Linux editor uses the same camera layer for an imported camera clip.

The GPU warp path remains the Linux GStreamer implementation; Windows
composites in the shared ffmpeg graph and the camera pass. Hardware decode
is available as an opt-in (`APEXSHOT_EXPORT_HWDECODE=1` adds
`-hwaccel d3d11va` on Windows).

## Encoders

`hardware_encode.rs` probes every candidate by encoding a few synthetic
frames with the export flags, not by trusting `ffmpeg -encoders`:

- Linux: NVENC, then VA-API (`format=nv12,hwupload`).
- Windows: NVENC, Quick Sync (`qsv`), AMF, then Media Foundation (`_mf`),
  with NVENC and VA-API arguments unchanged for existing exports.

The **Hardware acceleration** switch in the export dialog selects `Auto`;
turning it off keeps the software encoder. NVENC and VA-API keep constant
quantizer arguments. Quick Sync, AMF and Media Foundation take a bitrate
from the shared rate model (`export_rate.rs`), which is also what the
dialog's size and time estimates use. HEVC checks `libx265` availability on
Windows as well as hardware HEVC encoders. A hardware encoder that fails the
probe or fails mid-export falls back to software, and the export progress
resets for the retry.

## Export dialog

`window/export_options.rs` is shared by both platforms: resolution, frame
rate, H.264/HEVC, quality tier, hardware acceleration, estimated size and
estimated export time. The rate model (`export_rate.rs`) supplies the CRF
curve, HEVC bits-per-pixel table, byte spreads and time model.

## Policy

- The hardware switch is off by default in the shared dialog, so Linux keeps
  its deterministic CRF export; Windows users opt in with the same switch.
  `APEXSHOT_EXPORT_HW_ENCODER` can still force a specific Linux encoder.
- A failed hardware export retries once on the software encoder with the
  progress bar reset.
- Exports cancel cleanly, remove scratch files, and report the finishing
  phase while the camera layer and sound are applied.
