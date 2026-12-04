//! Optional GPU inference for the redaction scan.
//!
//! On Windows the face pass runs its model through ONNX Runtime's DirectML
//! provider when `onnxruntime.dll` and `DirectML.dll` sit beside the
//! executable and a DirectX 12 GPU accepts the model. A missing library, a
//! machine without a usable GPU, or a failed run leaves it on the CPU engine.
//! The text models stay on the CPU: the recognizer's input size changes with
//! every batch of lines, and on the GPU it measured slower than the CPU.
//! Other platforms always use the CPU engine.

/// One model output: its shape and its row-major values.
pub(crate) type GpuOutput = (Vec<usize>, Vec<f32>);

#[cfg(windows)]
pub use imp::runtime_check;
pub(crate) use imp::GpuSession;

#[cfg(windows)]
mod imp {
    use super::GpuOutput;
    use anyhow::{anyhow, Context};
    use ort::environment::Environment;
    use ort::ep::directml::PerformancePreference;
    use ort::ep::DirectML;
    use ort::session::builder::GraphOptimizationLevel;
    use ort::session::Session;
    use ort::value::TensorRef;
    use std::path::{Path, PathBuf};
    use std::sync::{Mutex, OnceLock};

    /// Set to any non-empty value other than `0` to keep every scan on the CPU.
    const FORCE_CPU_ENV: &str = "APEXSHOT_REDACT_CPU";
    const RUNTIME_DLL: &str = "onnxruntime.dll";

    fn cpu_forced() -> bool {
        std::env::var_os(FORCE_CPU_ENV).is_some_and(|value| !value.is_empty() && value != "0")
    }

    fn runtime_candidates() -> Vec<PathBuf> {
        let mut candidates = Vec::new();
        if let Some(dir) = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf))
        {
            candidates.push(dir.join(RUNTIME_DLL));
        }
        // A development build runs from `target`, where nothing is staged; it
        // uses the copy `scripts/fetch-onnxruntime-windows.sh` puts in `dist`.
        #[cfg(debug_assertions)]
        candidates.push(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../dist/onnxruntime")
                .join(RUNTIME_DLL),
        );
        candidates
    }

    fn environment() -> Result<&'static Environment, String> {
        static ENVIRONMENT: OnceLock<Result<Environment, String>> = OnceLock::new();
        ENVIRONMENT
            .get_or_init(|| {
                let path = runtime_candidates()
                    .into_iter()
                    .find(|candidate| candidate.is_file())
                    .ok_or_else(|| format!("{RUNTIME_DLL} is not installed beside the editor"))?;
                ort::init_from(&path)
                    .map_err(|error| format!("could not load {}: {error}", path.display()))?
                    .build()
                    .map_err(|error| format!("could not start ONNX Runtime: {error}"))
            })
            .as_ref()
            .map_err(Clone::clone)
    }

    /// Load ONNX Runtime the way a scan would, without needing a GPU. The
    /// release smoke test calls it to prove the installed library loads.
    pub fn runtime_check() -> Result<(), String> {
        environment().map(|_| ())
    }

    /// One model on the GPU. A run that fails drops the session, so every
    /// later run of this model goes straight to the CPU engine.
    pub(crate) struct GpuSession {
        label: &'static str,
        session: Mutex<Option<Session>>,
    }

    impl GpuSession {
        pub(crate) fn load(model: &[u8], label: &'static str) -> Option<Self> {
            if cpu_forced() {
                eprintln!("[apexshot-redact] {label}: CPU ({FORCE_CPU_ENV} is set)");
                return None;
            }
            match build_session(model) {
                Ok(session) => {
                    eprintln!("[apexshot-redact] {label}: DirectML GPU");
                    Some(Self {
                        label,
                        session: Mutex::new(Some(session)),
                    })
                }
                Err(error) => {
                    eprintln!("[apexshot-redact] {label}: CPU ({error:#})");
                    None
                }
            }
        }

        /// Run the model on one input and return the named outputs in order.
        /// `None` means the caller should run the CPU engine instead.
        pub(crate) fn run(
            &self,
            shape: &[usize],
            data: &[f32],
            outputs: &[&str],
        ) -> Option<Vec<GpuOutput>> {
            let mut guard = self
                .session
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let session = guard.as_mut()?;
            match run_session(session, shape, data, outputs) {
                Ok(values) => Some(values),
                Err(error) => {
                    eprintln!(
                        "[apexshot-redact] {}: GPU run failed, continuing on the CPU: {error:#}",
                        self.label
                    );
                    *guard = None;
                    None
                }
            }
        }
    }

    fn build_session(model: &[u8]) -> anyhow::Result<Session> {
        let environment = environment().map_err(|error| anyhow!(error))?;
        // DirectML cannot run with memory patterns or parallel execution.
        let mut builder = Session::builder(environment)
            .map_err(|error| anyhow!("{error}"))?
            .with_optimization_level(GraphOptimizationLevel::Level3)
            .map_err(|error| anyhow!("{error}"))?
            .with_memory_pattern(false)
            .map_err(|error| anyhow!("{error}"))?
            .with_parallel_execution(false)
            .map_err(|error| anyhow!("{error}"))?
            // On a laptop with switchable graphics the default adapter is the
            // integrated GPU; ask for the discrete one, which a deliberate,
            // heavy scan should use.
            .with_execution_providers([DirectML::default()
                .with_performance_preference(PerformancePreference::HighPerformance)
                .build()
                .error_on_failure()])
            .map_err(|error| anyhow!("{error}"))?;
        builder
            .commit_from_memory(model)
            .map_err(|error| anyhow!("{error}"))
    }

    fn run_session(
        session: &mut Session,
        shape: &[usize],
        data: &[f32],
        outputs: &[&str],
    ) -> anyhow::Result<Vec<GpuOutput>> {
        let input = TensorRef::from_array_view((shape.to_vec(), data))
            .map_err(|error| anyhow!("{error}"))?;
        let results = session
            .run(ort::inputs![input])
            .map_err(|error| anyhow!("{error}"))?;
        outputs
            .iter()
            .map(|name| {
                let value = results
                    .get(name)
                    .with_context(|| format!("the model has no {name} output"))?;
                let (shape, values) = value
                    .try_extract_tensor::<f32>()
                    .map_err(|error| anyhow!("{error}"))?;
                Ok((
                    shape.iter().map(|&dim| dim.max(0) as usize).collect(),
                    values.to_vec(),
                ))
            })
            .collect()
    }
}

#[cfg(not(windows))]
mod imp {
    use super::GpuOutput;

    pub(crate) struct GpuSession;

    impl GpuSession {
        pub(crate) fn load(_model: &[u8], _label: &'static str) -> Option<Self> {
            None
        }

        pub(crate) fn run(
            &self,
            _shape: &[usize],
            _data: &[f32],
            _outputs: &[&str],
        ) -> Option<Vec<GpuOutput>> {
            None
        }
    }
}
