# ApexShot Blood models

Optional dev-time verification models written in Blood (https://blood-lang.org).
They are not part of the shipped app and are not wired into CI.

- `recording_busy.blood`: model-checks `RecordingBusyGuard` generation safety.
- `studio_trial.blood`: model-checks the Studio trial export cap.
- `auto_zoom.blood`: property-tests the automatic-zoom window math.

Run with Blood 0.0.22 (or newer) from this directory:

```sh
blood check
blood test --engine vm
blood lint
```

`--engine vm` runs tests without Clang. See
`docs/plans/BLOOD_LANGUAGE_EVALUATION.md` for the full assessment.
