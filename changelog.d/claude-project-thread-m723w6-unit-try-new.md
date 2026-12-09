### Changed

- `flui_platform::haptics::Intensity::new` and `Sharpness::new` are `try_new`: they return `None` for a value outside `0.0..=1.0`, as a fallible constructor is named across the workspace (AGENTS.md, "Rules a reader holds"). `TryFrom<f32>` is unchanged.
