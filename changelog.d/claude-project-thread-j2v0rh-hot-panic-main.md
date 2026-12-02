### Fixed

- A panic in a hot-reload plugin's code no longer aborts the host application. The scene function
  of `scene_plugin!` and the root view, mount and frame of `app_plugin!` run inside the plugin
  image's containment: the panic's text goes to stderr (logcat on Android), the frame is skipped,
  and the next frame builds again.
