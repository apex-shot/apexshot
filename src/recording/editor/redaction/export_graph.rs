//! The ffmpeg filter graph that covers redaction masks at source time, shared
//! by the Linux and Windows exporters.

use super::{RedactionLook, RedactionMask, RedactionStyle};
use crate::capture::editor::render::hybrid_blur_radius_passes;
use crate::recording::editor::model::DEFAULT_FRAME_RATE;
use std::collections::BTreeMap;

/// Build the mask-composited graph that covers `[0:v:0]`'s redaction boxes.
///
/// The source is split into the untouched picture, the styled effect, and a
/// black canvas. The scheduled boxes paint white on that canvas; a threshold
/// turns the result into a binary alpha, which is merged onto the effect and
/// overlaid back onto the untouched picture. The threshold matters: it keeps
/// every mask edge either fully opaque or fully transparent, so no partially
/// transparent pixel can leak.
///
/// `cmd_file` is the sendcmd script path, already escaped for a filter option.
pub(crate) fn redaction_cover_graph(
    look: RedactionLook,
    source_width: u32,
    source_height: u32,
    boxes: &str,
    cmd_file: &str,
) -> String {
    let effect = redaction_effect_filter(look, source_width, source_height);
    let mut graph = String::from("split=3[rdorig][rdfx][rdmask0];");
    // `lut` blanks the canvas far faster than a full-frame `drawbox` fill,
    // which spends its time handing slices to threads.
    graph.push_str("[rdmask0]format=yuv420p,lut=y=16:u=128:v=128,sendcmd=f=");
    graph.push_str(cmd_file);
    graph.push(',');
    graph.push_str(boxes);
    graph.push_str(",format=gray,lut=y='if(gt(val,127),255,0)'[rdmask];");
    graph.push_str("[rdfx]");
    graph.push_str(&effect);
    graph.push_str(",format=yuva420p[rdmain];");
    graph.push_str("[rdmain][rdmask]alphamerge[rdcover];");
    graph.push_str("[rdorig][rdcover]overlay=format=auto[rdout]");
    graph
}

pub(crate) fn redaction_effect_filter(look: RedactionLook, width: u32, height: u32) -> String {
    let width = width.max(1);
    let height = height.max(1);
    match look.style {
        RedactionStyle::Pixelate => {
            let block = (look.block_fraction() * f64::from(width)).round().max(2.0) as u32;
            // Downscale with area averaging, then upscale without smoothing so
            // the result is hard mosaic cells. Both dimensions are forced even
            // because the source is 4:2:0; `pixelize` is avoided on purpose,
            // older distro builds lack it.
            format!(
                "scale=w='max(2,trunc(ceil(iw/{block})/2)*2)':h='max(2,trunc(ceil(ih/{block})/2)*2)':flags=area,scale={width}:{height}:flags=neighbor"
            )
        }
        RedactionStyle::Blur => {
            // `apply_hybrid_blur` runs `passes` separable box blurs of
            // integer radius `r` over source-resolution pixels. One box of
            // half-width `r` averages `2r + 1` samples, so its variance is
            // `((2r + 1)^2 - 1) / 12 = r(r + 1) / 3`. Independent passes add
            // variance, so together they approximate a Gaussian with
            // `sigma = sqrt(passes * r(r + 1) / 3)`, which is
            // `r * sqrt(passes / 3) * sqrt(1 + 1/r)` for large `r`. ffmpeg's
            // `boxblur` with that radius and power is the same sequence of
            // boxes (a `2r + 1` window with replicated edges), so it tracks
            // the preview's passes more closely than a single `gblur` of that
            // sigma. Both read source pixels: the redaction graph runs before
            // any export resolution scale. The editor swaps in a 4x-downsampled
            // pass for regions over 400x400 px, which one filter covering every
            // mask size cannot follow, so very large masks may differ slightly
            // at the ends of the strength range.
            let (radius, passes) = hybrid_blur_radius_passes(look.blur_amount());
            format!("boxblur=luma_radius={radius}:luma_power={passes}")
        }
        RedactionStyle::Solid => "drawbox=x=0:y=0:w=iw:h=ih:c=black:t=fill".to_string(),
    }
}

pub(crate) fn redaction_filter(
    masks: &[&RedactionMask],
    start: f64,
    end: f64,
    frame_rate: f64,
) -> (String, String) {
    let frame_step = if frame_rate.is_finite() && frame_rate > 0.0 {
        1.0 / frame_rate
    } else {
        1.0 / DEFAULT_FRAME_RATE
    };
    let boxes = masks
        .iter()
        .enumerate()
        .map(|(index, _)| format!("drawbox@redact{index}=x=-2:y=0:w=1:h=1:c=white:t=fill"))
        .collect::<Vec<_>>()
        .join(",");
    let mut commands: BTreeMap<u64, Vec<String>> = BTreeMap::new();
    for (index, mask) in masks.iter().enumerate() {
        let target = format!("drawbox@redact{index}");
        for (span_index, span) in mask.spans.iter().enumerate() {
            if span.end <= start || span.start >= end {
                continue;
            }
            let activation = span.start.max(start);
            // `sendcmd` fires a command on the first frame at or after its
            // timestamp. Land activation half a frame early so timestamp
            // rounding can never push it past the frame the span must cover.
            let at = command_time(activation - frame_step * 0.5, start);
            let updates = commands.entry(at).or_default();
            updates.push(format!(
                "{target} w ceil(iw*{:.9})-floor(iw*{:.9})",
                span.rect.right, span.rect.left
            ));
            updates.push(format!(
                "{target} h ceil(ih*{:.9})-floor(ih*{:.9})",
                span.rect.bottom, span.rect.top
            ));
            updates.push(format!("{target} y floor(ih*{:.9})", span.rect.top));
            updates.push(format!("{target} x floor(iw*{:.9})", span.rect.left));
            // A contiguous run of spans keeps the drawbox on: the next span's
            // activation only moves it. Deactivating between neighbours would
            // need an off command inside the run, and with the half-frame
            // margin that off command would land on a frame the next span
            // still covers.
            let continues = mask
                .spans
                .get(span_index + 1)
                .is_some_and(|next| next.start <= span.end + 1e-9);
            if span.end < end && !continues {
                // Deactivation half a frame late: rounding must never switch
                // the mask off one frame early, and one extra masked frame is
                // harmless next to a leak.
                commands
                    .entry(command_time(span.end + frame_step * 0.5, start))
                    .or_default()
                    .push(format!("{target} x -iw"));
            }
        }
    }
    let mut script = String::new();
    for (microseconds, updates) in commands {
        let seconds = microseconds as f64 / 1_000_000.0;
        script.push_str(&format!("{seconds:.6} {};\n", updates.join(",")));
    }
    (script, boxes)
}

pub(crate) fn command_time(source_time: f64, start: f64) -> u64 {
    ((source_time - start).max(0.) * 1_000_000.).round() as u64
}
