### Fixed

- `flui-driver`'s Windows lane drives an app while a screen reader runs. NVDA takes the keys it has commands for and sends them on itself, which the lane took for the person's own and ended the run (`interrupted_by_user`); it now lets an injected key pass while a screen reader says that it runs. `lane::windows::activity::foreign` takes that as its second argument.
