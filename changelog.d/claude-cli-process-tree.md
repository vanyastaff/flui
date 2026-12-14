### Fixed

- On Windows a cancelled `flui build` ends everything its build tool started: the tool runs in a kill-on-close job, which `flui` releases once the tool exits on its own, so a Gradle daemon left for the next build keeps running.
