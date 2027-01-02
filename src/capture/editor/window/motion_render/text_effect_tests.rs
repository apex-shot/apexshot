#[cfg(test)]
mod text_effect_matrix {
    use super::*;
    use crate::recording::editor::model::MotionTextAnimation as A;

    const WIDTH: i32 = 640;
    const HEIGHT: i32 = 360;
    const CLIP: f64 = 4.0;
    const TEXTS: [&str; 2] = ["Go now", "Every title keeps moving while the sentence runs on"];

    /// A clip of `lines` title lines reading `text`, from 0 to `end`.
    fn title(lines: usize, text: &str, end: f64) -> MotionState {
        let mut motion = MotionState::default();
        let index = motion.add_text_at(0.0).expect("title");
        motion.set_text_range(index, 0.0, end);
        for _ in 1..lines {
            motion.add_text_line().expect("line");
        }
        for line in &mut motion.text_segments {
            line.text = text.into();
        }
        motion
    }

    fn animated(
        settled: &MotionState,
        phase: u8,
        effect: A,
        scope: MotionTextScope,
    ) -> MotionState {
        let mut motion = settled.clone();
        for line in &mut motion.text_segments {
            match phase {
                0 => line.animation = effect,
                1 => line.format.emphasis_animation = effect,
                _ => line.format.exit_animation = effect,
            }
            line.set_phase_scope(phase, scope);
            line.transition_duration = 1.0;
            line.typewriter_time = 1.0;
            line.format.exit_duration = 1.0;
            line.format.emphasis_duration = 2.0;
        }
        motion
    }

    /// The titles alone, as the compositor paints them at `time`.
    fn render(motion: &MotionState, time: f64) -> Vec<u8> {
        let mut surface = ImageSurface::create(Format::ARgb32, WIDTH, HEIGHT).unwrap();
        {
            let context = Context::new(&surface).unwrap();
            let (width, height) = (f64::from(WIDTH), f64::from(HEIGHT));
            let stage = MotionStage::output(width, height);
            let composition = motion_canvas(width, height, &motion.appearance, &motion.frame);
            let card = CardLayout::new(composition, stage, MotionTransform::default(), (0.5, 0.5));
            let group = outside_text_layout_at(&context, stage, motion, time, composition)
                .expect("titles");
            paint_outside_motion_text(&context, card, stage, motion, time, &group);
        }
        surface.flush();
        let data = surface.data().unwrap().to_vec();
        data
    }

    /// Pixels whose coverage differs visibly.
    fn changed(a: &[u8], b: &[u8]) -> usize {
        a.chunks_exact(4)
            .zip(b.chunks_exact(4))
            .filter(|(a, b)| a[3].abs_diff(b[3]) > 8)
            .count()
    }

    fn visible(frame: &[u8]) -> bool {
        frame.chunks_exact(4).any(|pixel| pixel[3] > 8)
    }

    /// The first and last rows holding ink.
    fn ink_rows(frame: &[u8]) -> (usize, usize) {
        let rows: Vec<_> = frame
            .chunks_exact(WIDTH as usize * 4)
            .enumerate()
            .filter(|(_, row)| visible(row))
            .map(|(y, _)| y)
            .collect();
        (
            *rows.first().expect("ink"),
            *rows.last().expect("ink"),
        )
    }

    /// Runs `check` for every effect of a stage x every grouping x 1 to 3
    /// lines x short and long text, and reports every failing case by name.
    fn matrix(
        phase: u8,
        check: impl Fn(&MotionState, &MotionState, A, MotionTextScope) -> Vec<&'static str>,
    ) {
        let mut failures = Vec::new();
        for (size, text) in ["short", "long"].into_iter().zip(TEXTS) {
            for lines in 1..=3 {
                let settled = title(lines, text, CLIP);
                for &effect in A::phase_animations(phase) {
                    if effect == A::None {
                        continue;
                    }
                    for scope in MotionTextScope::ALL {
                        let motion = animated(&settled, phase, effect, scope);
                        for problem in check(&settled, &motion, effect, scope) {
                            failures.push(format!(
                                "{effect:?} by {scope:?}, {lines} lines, {size} text: {problem}"
                            ));
                        }
                    }
                }
            }
        }
        assert!(
            failures.is_empty(),
            "{} failures:\n{}",
            failures.len(),
            failures.join("\n")
        );
    }

    /// A single typed unit appears at once, which only happens for a grouping
    /// Typewriter does not offer.
    fn has_a_middle(phase: u8, effect: A, scope: MotionTextScope) -> bool {
        !matches!(effect, A::Typewriter | A::TypewriterOut)
            || effect.supports_scope_in_phase(phase, scope)
    }

    #[test]
    fn every_enter_effect_starts_hidden_moves_and_settles() {
        matrix(0, |settled, motion, effect, scope| {
            let rest = render(settled, 2.0);
            let start = render(motion, 0.0);
            let mut problems = Vec::new();
            if visible(&start) || changed(&start, &rest) == 0 {
                problems.push("does not start hidden");
            }
            let middle = render(motion, 0.5);
            if has_a_middle(0, effect, scope)
                && (changed(&middle, &rest) == 0 || changed(&middle, &start) == 0)
            {
                problems.push("does not move halfway through");
            }
            if render(motion, 1.0) != rest {
                problems.push("does not end settled");
            }
            problems
        });
    }

    #[test]
    fn every_emphasis_effect_moves_and_settles() {
        matrix(1, |settled, motion, effect, _| {
            let rest = render(settled, 2.0);
            // Three tenths into a loop, or into the clip for Grow and Shrink.
            let middle = if effect.emphasis_loop_period().is_some() {
                0.6
            } else {
                1.2
            };
            let mut problems = Vec::new();
            if changed(&render(motion, middle), &rest) == 0 {
                problems.push("does not move during the hold");
            }
            if render(motion, CLIP) != rest {
                problems.push("does not end settled");
            }
            problems
        });
    }

    #[test]
    fn every_exit_effect_starts_settled_moves_and_ends_hidden() {
        matrix(2, |settled, motion, effect, scope| {
            let rest = render(settled, 2.0);
            let mut problems = Vec::new();
            if render(motion, CLIP - 1.0) != rest {
                problems.push("does not start settled");
            }
            let middle = render(motion, CLIP - 0.5);
            let end = render(motion, CLIP);
            if has_a_middle(2, effect, scope)
                && (changed(&middle, &rest) == 0 || changed(&middle, &end) == 0)
            {
                problems.push("does not move halfway through");
            }
            if visible(&end) {
                problems.push("does not end hidden");
            }
            problems
        });
    }

    #[test]
    fn every_offered_grouping_looks_different_on_a_three_line_clip() {
        let settled = title(3, TEXTS[0], CLIP);
        let mut failures = Vec::new();
        for phase in 0..3 {
            for &effect in A::phase_animations(phase) {
                if effect == A::None {
                    continue;
                }
                let time = match phase {
                    0 => 0.5,
                    1 if effect.emphasis_loop_period().is_some() => 0.6,
                    1 => 1.2,
                    _ => CLIP - 0.5,
                };
                let frames: Vec<_> = MotionTextScope::ALL
                    .into_iter()
                    .filter(|&scope| effect.supports_scope_in_phase(phase, scope))
                    .map(|scope| {
                        let motion = animated(&settled, phase, effect, scope);
                        (scope, render(&motion, time))
                    })
                    .collect();
                for (index, (scope, frame)) in frames.iter().enumerate() {
                    for (other, second) in &frames[index + 1..] {
                        if changed(frame, second) == 0 {
                            failures.push(format!(
                                "phase {phase} {effect:?}: {scope:?} matches {other:?}"
                            ));
                        }
                    }
                }
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn typing_runs_down_the_lines_and_erasing_runs_back_up() {
        let settled = title(3, TEXTS[0], CLIP);
        let (top, bottom) = ink_rows(&render(&settled, 2.0));
        let first_line = top + (bottom - top) / 3;
        for scope in [MotionTextScope::Character, MotionTextScope::Word] {
            let typing = animated(&settled, 0, A::Typewriter, scope);
            let (_, last) = ink_rows(&render(&typing, 0.1));
            assert!(last <= first_line, "{scope:?} typing: {last} > {first_line}");
            let erasing = animated(&settled, 2, A::TypewriterOut, scope);
            let (_, last) = ink_rows(&render(&erasing, CLIP - 0.1));
            assert!(last <= first_line, "{scope:?} erasing: {last} > {first_line}");
        }
    }

    #[test]
    fn a_block_grows_about_one_centre() {
        let settled = title(3, TEXTS[0], CLIP);
        let motion = animated(&settled, 1, A::Grow, MotionTextScope::Block);
        let (top, bottom) = ink_rows(&render(&settled, 2.0));
        let (grown_top, grown_bottom) = ink_rows(&render(&motion, 2.0));
        let (height, grown) = (bottom - top, grown_bottom - grown_top);
        // Lines growing each about its own centre would add only a few rows.
        assert!(grown > height + height * 8 / 100, "{height} -> {grown}");
    }

    #[test]
    fn a_short_clip_plays_both_transitions() {
        let settled = title(2, TEXTS[0], 0.5);
        let mut motion = settled.clone();
        for line in &mut motion.text_segments {
            line.animation = A::Fade;
            line.transition_duration = 1.0;
            line.format.exit_animation = A::Fade;
            line.format.exit_duration = 1.0;
        }
        let rest = render(&settled, 0.25);
        assert!(!visible(&render(&motion, 0.0)));
        assert!(changed(&render(&motion, 0.125), &rest) > 0);
        assert!(render(&motion, 0.25) == rest);
        assert!(changed(&render(&motion, 0.375), &rest) > 0);
        assert!(!visible(&render(&motion, 0.5)));
        for line in &mut motion.text_segments {
            line.format.emphasis_animation = A::Pulse;
            let (start, end) = line.emphasis_window();
            assert!(end - start > 0.1, "no time left for emphasis: {start}..{end}");
        }
    }
}
