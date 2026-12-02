### Removed

- **`flui-hot-reload`**: the worker reload path, which images replace (ADR-0394 §7):
  `WorkerReloadHook`, `WorkerReloadDriver`, `WorkerPlugin`, `WorkerPollOutcome`,
  `hot_reload_worker!`, `get_worker_build_ptr`, `host_register_fn`, `worker_artifact_stamp`,
  `DEFAULT_FINGERPRINT`, `RegisterWorkerBuildFn`, `HostRequestRebuildFn`, `request_rebuild`,
  `register_request_rebuild`, `RebuildHookRegistration`, `WorkerBuildEnv`, `env::WORKER_PLUGIN`,
  `LoadError::InitFailed`, and `BuildManifest::FILE_NAME`, `beside` and `read`; an image's
  manifest is read with `BuildManifest::read_file`. The scene plugin (`scene_plugin!`,
  `app_plugin!`, `ScenePluginHook`) stays.
- **`flui-cli`**: `flui run` of a host/worker project. `flui.toml`'s `[hot_reload]` section is no
  longer read; a project the removed `flui create --hot-reload` wrote moves to one crate whose
  library holds `#[flui::main]`, which `flui run` reloads as images.
- **`flui-app`**: the warning that `FLUI_WORKER_PLUGIN` is set while no reload hook is installed.
- **`flui-view`**: `DevReloadHook::reassemble_requested`, which only a worker's rebuild request
  answered; a reassemble is now always to a version the hook reported.
