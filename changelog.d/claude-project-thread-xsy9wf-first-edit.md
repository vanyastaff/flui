### Fixed

- `flui run` no longer waits 5 s on the first edit after the app starts with images: the watch of
  the app's reload outcomes answered that it subscribed only at its deadline, so the first image
  was published unwatched after a warning that the agent did not answer.
